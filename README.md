# Aurora

**Aurora plays YouTube videos for sustained periods, with picture and sound.**
Pass it a watch page:

```bash
scripts/vendor_patches.py apply   # once, see "Run"
cargo run --release -- "https://www.youtube.com/watch?v=9Y8OA70vmeY"
```

<img width="1433" height="1036" alt="image" src="https://github.com/user-attachments/assets/ff5218d5-b881-4b92-8c7e-5395e9e9bad1" />


Youtube results page:
<img width="2048" height="1126" alt="image" src="https://github.com/user-attachments/assets/7c85966b-87c6-4b53-bc73-7eb273e23530" />
<img width="2556" height="1404" alt="image" src="https://github.com/user-attachments/assets/35eb31b3-a4c8-4f09-a0c7-d58f096c4ce9" />
<img width="1442" height="1030" alt="image" src="https://github.com/user-attachments/assets/cb0955cf-6b8e-4073-befc-30bf13280651" />

Visual parity with chrome in some pages:
<img width="3072" height="740" alt="image" src="https://github.com/user-attachments/assets/6e4096c5-0499-4613-8009-b222cebc37cf" />
Youtube consent:
<img width="1431" height="1056" alt="image" src="https://github.com/user-attachments/assets/6077ef4f-95b6-44c4-b8ff-e537d2915fc1" />
Wikipedia:
<img width="1080" height="794" alt="image" src="https://github.com/user-attachments/assets/6cc98bcf-0cea-42de-8d1c-707923a3ef52" />

Aurora is an experimental Rust browser-engine prototype. Today it is a crate
and a binary for loading HTML from a string, URL, or fixture; running a partial
V8-backed DOM/BOM bridge; laying out and painting enough of the document to
produce pixels; and showing the result in a native window or writing it to an
image file.

It is not a production browser, a spec-complete engine, or a from-scratch
implementation of every browser subsystem. Aurora integrates the hard browser
parts it needs: V8 for JavaScript, blitz-dom/Stylo for much of DOM/CSS/layout,
blitz-paint plus Vello/WGPU for rendering, and reqwest/rustls for network
fetching. The Aurora-owned work is the integration layer, runner, capability
model, DOM bridge, rendering glue, and the path toward an agent-controlled
browser surface.

## Current Status

- Package: `aurora-engine`; import path: `aurora`.
- Binary: `aurora`.
- Rust: edition 2024, minimum toolchain 1.85.
- JavaScript: V8 only. Earlier SpiderMonkey and Boa experiments were removed;
  unsupported `AURORA_JS_ENGINE` values fall back to V8.
- Rendering: windowed rendering uses winit, WGPU, Vello, blitz-dom, and
  blitz-paint. Headless rendering uses an offscreen renderer and has a legacy
  layout fallback.
- Fetching: `http://`, `https://`, `file://`, and `data:` are supported by the
  internal fetch path. `file://` access is gated by the runner identity's
  `ReadWorkspace` capability.
- Public API: small facade re-exported from the crate root:
  `Browser`, `BrowserBuilder`, `Capabilities`, `Page`, and `Error`.
- YouTube: public videos play on the watch page for sustained periods, signed
  out, through Media Source Extensions. On 24 December 2026 one played in a
  window at 720p for more than 20 minutes with no break in the sound and no
  reload, and for 40 minutes without a window, until YouTube's "Still watching?"
  prompt paused it.
- Main benchmark: play a YouTube video for one hour without interruption in a
  visible window. Full YouTube navigation and login are not covered.

The most important technical debt is that Aurora still has both a legacy DOM /
layout path and a Blitz render document. The live renderer is moving toward
Blitz as the authoritative rendering path, but the legacy tree is still used for
tests, screenshots, JS layout accessors, and some input paths.

## Embedding API

```rust
use aurora::{Browser, Capabilities};

let browser = Browser::builder()
    .capabilities(Capabilities::sandboxed())
    .build();

let page = browser.load_html("<h1>Hello, Aurora</h1>");
let png = page.render_png(800, 600).unwrap();
std::fs::write("hello.png", png).unwrap();
```

`Browser::load_html` renders in-memory HTML without fetching. `Browser::load_url`
currently checks the public `network` capability before accepting a URL. The
binary runner has the fuller identity/capability path for network and local
workspace reads.

## Architecture

| Area | Current implementation |
|------|------------------------|
| Runner | CLI parsing, fixture loading, startup pipeline, script fetching |
| Window | `winit` event loop, scroll/input handling, browser chrome |
| JavaScript | V8 runtime in `src/js_v8`, behind the `JsRuntime` trait |
| DOM bridge | Rust-side node registry plus partial DOM/BOM bindings |
| Rendering document | `blitz-dom` plus `blitz-paint` for the primary render path |
| Legacy DOM/layout | Hand-rolled parser, style tree, and layout tree still used by tests and compatibility paths |
| GPU rendering | Vello and WGPU through `anyrender_vello` |
| Networking | Custom fetch module over reqwest/rustls plus local file/data URL support |
| Media | Media Source Extensions and direct playback of URLs and Blobs, decoded with FFmpeg, with audio output (`media-ffmpeg`, on by default) |

The JavaScript bridge is intentionally partial. It includes enough document,
element, node, timer, observer, storage, location, fetch, and XHR surface area
for real-world scripts to initialize more often, but many APIs are stubs or
compatibility shims rather than browser-correct implementations.

## What Works Best

- Playing public YouTube videos from their watch page.
- Rendering local fixtures from `fixtures/<name>/index.html`.
- Capturing screenshots for visual regression tests.
- Exercising HTML/CSS/layout/rendering behavior in focused tests.
- Running simple pages and some modern-page bootstrap paths.
- Investigating YouTube hydration and custom-element behavior as a benchmark.

## Known Limits

Aurora does not yet claim:

- full HTML parser correctness;
- broad CSS property and layout coverage;
- browser-grade JavaScript scheduling semantics;
- full DOM, BOM, Web API, storage, cookie, navigation, or media behavior;
- robust security isolation suitable for hostile content;
- full YouTube rendering, navigation, or account state;
- playback of every YouTube video: live streams, DRM-protected videos and
  signed-in playback are untested or unsupported, some frames can be dropped, and
  a change on YouTube's side can break playback;
- Web Platform Tests compliance.

## Run

Aurora builds against patched copies of blitz-dom, blitz-paint and stylo.
Build them once before the first `cargo` command, and again after pulling a
change to `scripts/patches/` (it is a no-op otherwise):

```bash
scripts/vendor_patches.py apply
```

```bash
# Bundled demo page
cargo run

# Fetch a URL
cargo run -- https://example.com/

# Run a fixture from fixtures/<name>/index.html
cargo run -- --fixture google-homepage
cargo run -- --fixture aurora-search
cargo run -- --fixture demo

# Local files require explicit workspace-read permission in the runner
cargo run -- --allow-workspace-read file:///absolute/path/to/page.html

# Debug dumps
cargo run -- --fixture google-homepage --debug-dom --debug-style --debug-layout
```

If no display server is available, the runner skips window creation unless a
screenshot path is provided.

## Screenshots

```bash
# Write one render
AURORA_SCREENSHOT=tests/screenshots/google-homepage.png \
  cargo run -- --fixture google-homepage

# Makefile helpers
make screenshot FIXTURE=google-homepage
make mockup-screenshot
make all-renders
```

The screenshot helpers set viewport and output dimensions through environment
variables such as `AURORA_VIEWPORT_WIDTH`, `AURORA_VIEWPORT_HEIGHT`,
`AURORA_SCREENSHOT_WIDTH`, and `AURORA_SCREENSHOT_HEIGHT`.

Generated fixture renders live under `tests/screenshots/`.

## Recording network traffic

```bash
AURORA_RECORD=/tmp/aurora-capture cargo run --release -- "https://www.youtube.com/"
```

Every HTTP(S) exchange is written to the directory: `index.jsonl` lists the
requests in order (method, URL, status, headers, body path), and `bodies/`
holds each distinct request and response body once. Recordings can contain
cookies and other server data, so keep them out of the repository.

```bash
AURORA_REPLAY=/tmp/aurora-capture cargo run --release -- "https://www.youtube.com/"
```

Replay answers every request from the recording, matching on method, URL and
request body, and never touches the network. A request that is not in the
recording fails and is printed as a `replay miss`. Under replay, `Math.random` uses a
fixed seed and `Date` starts at the recording's earliest `Date` response
header. Timers, `requestAnimationFrame` and `Date` run on a virtual clock that
moves only when the event loop waits, so two headless replays of a capture fire
the same callbacks in the same order however fast the machine is. In a window
the clock follows real time from the moment the window opens.

## YouTube scorecard

```bash
make yt-capture                       # record pages into .captures/ (live network)
make yt-scorecard JSON=score.json     # replay them offline and print a table
make yt-scorecard BASELINE=score.json # same, flagging any page that got worse
```

The pages are listed in `scripts/scorecard/pages.txt`. Each run replays the
captures with `AURORA_REPLAY`, so results are identical from run to run, and
`scripts/scorecard/probe.js` measures the composed tree (shadow roots
included): elements, visible text, result items, distinct and duplicated
videos, items misplaced directly under a shadow root, zero-size items, and page
height. JS errors and replay misses come from the log. Captures hold anonymous visitor
cookies and IP-derived locale, so `.captures/` is ignored by git.

The scorecard exits nonzero for crashes, timeouts, launch failures, or missing
or invalid probe metrics, even without a baseline. The table includes each
process's exit status, and `--json` preserves results from failed runs. With a
baseline, missing pages also fail the comparison. To compare only selected
captures, run `scripts/yt_scorecard.py --baseline score.json yt-search`;
unknown capture names are rejected before replay starts.

Run the scorecard tooling tests with
`python3 -B -m unittest discover -s scripts -p 'test_*.py'`.


```bash
cargo test

# Visual regression tests
make check-snapshots

# Refresh visual snapshots
make update-snapshots
```

## Docker

```bash
docker build -t aurora .
docker run --rm aurora --fixture google-homepage

mkdir -p /tmp/aurora-renders
docker run --rm \
  -e AURORA_SCREENSHOT=/out/google-homepage.png \
  -v /tmp/aurora-renders:/out \
  aurora --fixture google-homepage
```

The image copies the release binary plus `fixtures/` and `fonts/`.

## Longer-Term Direction

Aurora is being shaped toward a capability-gated, user-owned browser surface.
The longer-term direction includes DID-native identity, AT Protocol integration,
and stronger explicit authority boundaries for local and remote resources.
Those are goals, not completed product claims.

## Roadmap

The near-term work is narrower:

1. Keep the V8 DOM bridge stable enough for large modern bundles.
2. Reduce dual-DOM divergence between the JS-visible tree and the Blitz render
   document.
3. Keep YouTube playback going for an hour in a window, with fewer dropped
   frames.
4. Expand from the watch page toward broader navigation, media, input, and
   performance work.

## License

Mozilla Public License 2.0, Copyright 2024-2026 Aurora Contributors
