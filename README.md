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

Aurora is an experimental browser engine in Rust. It is a crate and a binary
that load pages from a URL, a string or a fixture, run their JavaScript, lay
them out, and show them in a native window or write them to an image file.

It is not a production browser, a spec-complete engine, or a from-scratch
implementation of every browser subsystem. Aurora integrates the hard parts it
needs: V8 for JavaScript, Blitz and Stylo for CSS and layout, Vello and WGPU for
painting, FFmpeg for decoding, and reqwest/rustls for the network. The
Aurora-owned work is what turns those into a browser: the DOM and Web APIs, the
event loop, frames, media playback, the capability model, and the window.

## Current Status

- Package: `aurora-engine`; import path: `aurora`.
- Binary: `aurora`.
- Rust: edition 2024, version 1.102 or newer. `rust-toolchain.toml` pins the
  nightly that rustup installs.
- JavaScript: V8, with a separate context for each window and same-origin frame.
- Rendering: Blitz and Stylo do style and layout, Vello and WGPU paint. Headless
  renders use the same path offscreen and fall back to Aurora's older layout
  engine if painting fails.
- Fetching: `http://`, `https://`, `file://` and `data:`. The runner refuses
  `file://` unless it is started with `--allow-workspace-read`.
- Public API: a small facade at the crate root: `Browser`, `BrowserBuilder`,
  `Page`, `Capabilities`, `FileAccess` and `Error`.
- YouTube: public videos play on the watch page for sustained periods, signed
  out, through Media Source Extensions. On 24 December 2026 one played in a
  window at 720p for more than 20 minutes with no break in the sound and no
  reload, and for 40 minutes without a window, until YouTube's "Still watching?"
  prompt paused it.
- Main benchmark: play a YouTube video for one hour without interruption in a
  visible window. Full YouTube navigation and login are not covered.

The main technical debt is that some Web APIs are still written in JavaScript
instead of Rust, and that the older DOM layout path still exists next to Blitz
for tests, debug dumps and fallbacks. Both are being removed step by step.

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

`Browser::load_html` loads in-memory HTML, and `Browser::load_url` fetches a
page. Both are sandboxed by default: network and local file access are off until
`Capabilities` grants them, and `load_url` returns `Error::CapabilityDenied`
otherwise.

## Architecture

| Area | Current implementation |
|------|------------------------|
| Runner | CLI parsing, startup pipeline, script loading, screenshots |
| Window | `winit` event loop, tabs, address bar, session history, input. The browser chrome is written in Dioxus and drawn by Aurora itself |
| JavaScript | V8 runtime in `src/js_v8`, behind the `JsRuntime` trait |
| Web APIs | Bindings generated from the WebIDL in `idl/`, plus native Rust interfaces. The rest are scripts in `src/js_polyfills` that are being replaced |
| Style and layout | `blitz-dom` with Stylo, Taffy and Parley, kept in step with Aurora's DOM |
| Painting | `blitz-paint` with Vello and WGPU |
| Networking | reqwest/rustls with an HTTP cache, cookies, CORS and `Sec-Fetch-*` headers |
| Media | Media Source Extensions and direct playback of URLs and Blobs, decoded with FFmpeg, with audio output (`media-ffmpeg`, on by default) |
| Older layout | Aurora's own style and layout trees, used by tests, debug dumps and fallbacks |

Aurora builds against patched copies of `blitz-dom`, `blitz-paint`, `stylo` and
`fontique`. The patches are in `scripts/patches/`.

## What Works Best

- Playing public YouTube videos from their watch page.
- Rendering YouTube's home, search and channel pages, signed out.
- Custom elements, Shadow DOM and slots, as large component-based sites use them.
- Same-origin iframes with their own window, scripts and messaging.
- Loading simple pages and local fixtures, and taking screenshots of them.

## Known Limits

Aurora does not yet claim:

- robust security isolation suitable for hostile content: pages run in the
  browser's own process, without an operating system sandbox;
- full YouTube navigation or account state;
- playback of every YouTube video: live streams, DRM-protected videos and
  signed-in playback are untested or unsupported, some frames can be dropped, and
  a change on YouTube's side can break playback;
- cross-origin iframes, or complete layout and painting inside iframes;
- workers, service workers, IndexedDB, WebRTC, Web Audio or DRM;
- complete DOM, CSS, form, storage or navigation behavior;
- Web Platform Tests compliance: on 24 December 2026 it passed 6,135 of 9,884
  subtests in `dom/nodes` and `dom/events`.

## Requirements

Aurora is developed on Linux. On Debian or Ubuntu the build needs:

```bash
sudo apt-get install \
  git python3 pkg-config clang \
  libfontconfig1-dev libwayland-dev libxkbcommon-dev \
  libx11-dev libx11-xcb-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev \
  libasound2-dev libavcodec-dev libavdevice-dev libavfilter-dev \
  libavformat-dev libavutil-dev libswresample-dev libswscale-dev
```

The last two lines are for media; development uses FFmpeg 6.1. To build without
media, use `--no-default-features --features v8`. The first build also downloads
a prebuilt V8.

## Run

Build the patched crates once before the first `cargo` command, and again after
pulling a change to `scripts/patches/` (it is a no-op otherwise):

```bash
scripts/vendor_patches.py apply
```

```bash
# Bundled demo page
cargo run

# A real site; use a release build, debug builds are slow
cargo run --release -- https://example.com/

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

In the window, `Ctrl+L` edits the address, `Ctrl+T` and `Ctrl+W` open and close
tabs, `Ctrl+Tab` switches between them, `Alt+Left` and `Alt+Right` go back and
forward, and `F11` toggles fullscreen. Media keys control the page's player.

Cookies and `localStorage` are kept in `~/.local/share/aurora/profiles/`. Set
`AURORA_PROFILE=<name>` to use a separate profile.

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

## Tests

```bash
# Library tests; run them on one thread
cargo test --lib -- --test-threads=1

# Visual regression tests
make check-snapshots

# Refresh visual snapshots
make update-snapshots

# Web Platform Tests: fetch the pinned checkout once, then compare with
# tests/wpt/expectations/
make wpt-fetch
make wpt WPT_PATHS="dom/nodes shadow-dom"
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

The image copies the release binary plus `fixtures/` and `fonts/`. The
`Dockerfile` does not install the FFmpeg and ALSA packages listed above yet, so
it needs updating before it builds with media.

## Longer-Term Direction

Aurora is being shaped toward a capability-gated, user-owned browser surface.
The longer-term direction includes DID-native identity, AT Protocol integration,
and stronger explicit authority boundaries for local and remote resources.
Those are goals, not completed product claims.

## Roadmap

The near-term work is narrower:

1. Keep YouTube playback going for an hour in a window, with fewer dropped
   frames.
2. Replace the remaining JavaScript polyfills with native Rust.
3. Finish iframes: layout and painting, cross-origin documents, and moving nodes
   between documents.
4. Retire the older layout path.
5. Broaden navigation, forms and input beyond the pages tested today.

## License

Mozilla Public License 2.0, Copyright 2024-2026 Aurora Contributors
