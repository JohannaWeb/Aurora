# Aurora

**A new browser engine in Rust, built by composition.**

https://github.com/user-attachments/assets/22b8776d-7f95-4444-ac61-a9215a66fce6

Aurora takes the best open parts there are and makes one engine out of them: V8
runs the JavaScript, Stylo and Blitz do style and layout, Vello paints, and
FFmpeg decodes. What makes them a browser is Aurora's own: one DOM that all of
them share, the Web APIs, the event loop, loading, media playback, permissions,
and a window with tabs.

It plays YouTube videos at full length and live streams on Twitch, with picture
and sound:

```bash
scripts/vendor_patches.py apply   # once, see "Build and run"
cargo run --release -- "https://www.youtube.com/watch?v=9Y8OA70vmeY"
```
<img width="2048" height="1124" alt="image" src="https://github.com/user-attachments/assets/693bfd53-0315-4491-ae8e-7bd4bf93f1c8" />
<img width="2133" height="1199" alt="image" src="https://github.com/user-attachments/assets/0e0eb8f1-aef0-4e13-8570-df571a50e354" />

Aurora is experimental and made by one person. It isn't ready to be your everyday
browser: read [Known Limits](#known-limits) before you log in anywhere.

## Why composition

Most engines are written as a whole. Aurora starts from the other end: many of
the hardest parts of a browser already exist as good open source libraries, so
the work goes into making them act as one.

That is harder than it sounds. When a script changes a single node, style,
layout, painting, hit testing and events all have to agree on what happened, and
no library gives you that by itself. That agreement is what Aurora is about.

| Part | Comes from | What Aurora adds |
| --- | --- | --- |
| JavaScript | V8 | Windows, frames and workers, the event loop, custom element reactions, and bindings generated from WebIDL (`idl/`) |
| DOM and layout | Blitz, with Taffy and Parley | Shadow DOM, slots, fragments, templates and animation events, as patches to Blitz; the DOM interfaces scripts see |
| Style | Stylo, the style engine of Firefox and Servo | Styles made by scripts, more media features |
| HTML parsing | html5ever | Scripts and frames that start in the right order |
| Painting | Vello and wgpu | Video frames, selections, the browser's own controls |
| Media | FFmpeg and cpal | Media Source Extensions, buffering, and keeping picture and sound together |
| Network | reqwest and rustls | Cache, cookies, CORS, mixed content rules, recording and replay |
| Window | winit | Tabs, address bar, history, text input and the clipboard. The interface is written in Dioxus and drawn by Aurora itself |

### One DOM

Every page is one Blitz document. Scripts hold handles to its nodes, and the
renderer draws those same nodes, so there is no second tree to copy changes to
and nothing that can fall out of step. If Blitz or Stylo panics in the middle of
a change, Aurora catches it and rebuilds the page from its nodes.

### Patched crates

Aurora builds against patched copies of `blitz-dom`, `blitz-paint`, `stylo`,
`stylo_atoms` and `fontique`. The patches are small, separate commits in
[`scripts/patches/`](scripts/patches/README.md), and each one says why it exists
and when it can go.

## What works

- **YouTube**, signed out: home, search, channels and the watch page. A 59:32
  video has played from start to end in a window at 720p, with no break in the
  sound.
- **Twitch**, signed out: the start page, channels and live streams.
- **Web components:** custom elements, real Shadow DOM and slots.
- **Pages with many scripts:** same-origin iframes with their own windows,
  messaging, and dedicated web workers on threads of their own.
- **Typing:** text fields with a caret, selections, undo, copy, cut and paste.
  The text of a page can be selected and copied too.
- **A browser window:** tabs in a sidebar, favorite sites as tiles, session
  history, fullscreen and media keys.
- **Headless use:** screenshots without a window, and a small Rust API.

### Web Platform Tests

Aurora scores **about 54%** on the whole suite: 53.6% ± 2.4, estimated on
1 January 2027 from 1,110 test files picked at random. What Aurora can't run
counts as failed.

| Part of the suite | Score |
| --- | --- |
| The JavaScript language, which is mostly V8's work | 92% |
| Everything else | 26% |
| **All of it** | **54%** |

For comparison, Servo has 74% of the whole suite, Ladybird 84% and Chrome 91%, by
the results published on [wpt.fyi](https://wpt.fyi) in December 2026.

## Known Limits

**Security.** Aurora isn't hardened for hostile pages. Everything runs in one
process, without a sandbox from the operating system. Don't use it for accounts
that matter to you. [SECURITY.md](SECURITY.md) has the details and says how to
report a problem.

**Not there yet:**

- JavaScript modules: `<script type="module">` is skipped, and many newer sites
  need it;
- `WebSocket`, so there is no live chat;
- `contenteditable`, which message boxes and editors are often made of;
- a canvas that draws, and WebGL;
- cross-origin iframes;
- shared workers, service workers, IndexedDB, WebRTC, Web Audio and DRM.

**Rough edges:**

- A busy page also stops the window, because both share a thread. The picture
  can freeze for a few seconds during long playback.
- Only the active tab runs, and tabs are gone when the window closes.
- Inline elements report a size of zero to scripts.
- Some Web APIs are still written in JavaScript (`src/js_polyfills`) and are
  being replaced by Rust.
- A change on a site's side can break what works today.

## Requirements

Aurora is developed on Linux. macOS and Windows haven't been tested. On Debian or
Ubuntu the build needs:

```bash
sudo apt-get install \
  build-essential git python3 pkg-config \
  libfontconfig1-dev libwayland-dev libxkbcommon-dev \
  libx11-dev libx11-xcb-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev \
  libclang-dev libasound2-dev libavcodec-dev libavdevice-dev libavfilter-dev \
  libavformat-dev libavutil-dev libswresample-dev libswscale-dev
```

The last two lines are for media, which needs FFmpeg 6.0 or newer (Ubuntu 24.04,
Debian 13). To build without media, use `--no-default-features --features v8`.

You also need [rustup](https://rustup.rs). It installs the nightly compiler that
`rust-toolchain.toml` asks for. The first build downloads a prebuilt V8.

## Build and run

Patch the crates before the first build, and again after pulling a change to
`scripts/patches/`. It does nothing when they are up to date:

```bash
scripts/vendor_patches.py apply
```

Then open something. Use a release build for real sites, because debug builds are
slow:

```bash
cargo run --release -- https://example.com/

# The demo page that comes with Aurora
cargo run

# A page from fixtures/<name>/index.html
cargo run -- --fixture google-homepage

# A local file, which needs permission
cargo run -- --allow-workspace-read file:///absolute/path/to/page.html

# Print the DOM and the layout
cargo run -- --fixture google-homepage --debug-dom --debug-layout
```

| Keys | |
| --- | --- |
| `Ctrl+L` | Edit the address |
| `Ctrl+T`, `Ctrl+W` | Open or close a tab |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | Next or previous tab |
| `Alt+Left`, `Alt+Right` | Back or forward |
| `F11` | Fullscreen |
| Media keys | Control the page's player |

Cookies and `localStorage` are kept in `~/.local/share/aurora/profiles/`. Set
`AURORA_PROFILE=<name>` to use a separate profile.

### AppImage

`make appimage` packs Aurora into one file that runs on other x86-64 Linux
computers: `target/appimage/Aurora-<version>-x86_64.AppImage`. Building it needs
`nasm`, `meson` and `ninja`. The computer it runs on needs a Vulkan driver and a
glibc at least as new as the one it was built with. Logs go to
`~/.local/state/aurora/logs`.

### Docker

```bash
docker build -t aurora .
mkdir -p /tmp/aurora-renders
docker run --rm \
  -e AURORA_SCREENSHOT=/out/google-homepage.png \
  -v /tmp/aurora-renders:/out \
  aurora --fixture google-homepage
```

## Use it as a library

The package is called `aurora-engine` and is imported as `aurora`:

```rust
use aurora::{Browser, Capabilities};

let browser = Browser::builder()
    .capabilities(Capabilities::sandboxed())
    .build();

let page = browser.load_html("<h1>Hello, Aurora</h1>");
let png = page.render_png(800, 600).unwrap();
std::fs::write("hello.png", png).unwrap();
```

Pages get no access to the network or to local files until `Capabilities` grants
it. Without it, `Browser::load_url` returns `Error::CapabilityDenied`.

## Development

[CONTRIBUTING.md](CONTRIBUTING.md) has the conventions and says where help is
most useful.

### Tests

```bash
# Unit tests; run them on one thread
cargo test --lib -- --test-threads=1

# Compare renderings with stored pictures, or store new ones
make check-snapshots
make update-snapshots

# Web Platform Tests: fetch them once, then compare with tests/wpt/expectations/
make wpt-fetch
make wpt WPT_PATHS="dom/nodes shadow-dom"

# Tests of the scripts
python3 -B -m unittest discover -s scripts -p 'test_*.py'
```

### Screenshots

```bash
AURORA_SCREENSHOT=/tmp/page.png cargo run --release -- https://example.com/
make screenshot FIXTURE=google-homepage   # into tests/screenshots/
```

`AURORA_VIEWPORT_WIDTH`, `AURORA_VIEWPORT_HEIGHT`, `AURORA_SCREENSHOT_WIDTH` and
`AURORA_SCREENSHOT_HEIGHT` set the sizes.

### Recording and replay

Aurora can record everything a page loads and play it back without the network,
which makes a bug on a live site repeatable:

```bash
AURORA_RECORD=/tmp/capture cargo run --release -- "https://www.youtube.com/"
AURORA_REPLAY=/tmp/capture cargo run --release -- "https://www.youtube.com/"
```

`index.jsonl` lists the requests, and `bodies/` holds what was sent and received.
In a replay, `Math.random` has a fixed seed and time runs on a virtual clock, so
two headless runs fire the same callbacks in the same order. In a window, the
clock follows real time. A request that isn't in the recording fails and is
printed as a `replay miss`.

**Recordings can contain cookies and other private data.** Keep them out of the
repository.

### YouTube scorecard

```bash
make yt-capture                       # record the pages (live network)
make yt-scorecard JSON=score.json     # replay them and print a table
make yt-scorecard BASELINE=score.json # the same, and report what got worse
```

It counts what a page shows: elements, text, videos, and items that are missing,
doubled, misplaced or without a size. The pages are in
`scripts/scorecard/pages.txt`, and the recordings go to `.captures/`, which git
ignores. Crashes, timeouts and missing results make it fail, also without a
baseline.

## Roadmap

1. **One DOM** for scripts and the renderer. Done on 1 January 2027.
2. **Security:** fix what is known, then give each site a process of its own with
   a sandbox from the operating system.
3. **JavaScript modules**, `contenteditable` and `WebSocket`, which open up many
   more sites.
4. **A parallel renderer:** pages on their own threads, so that a busy page never
   stops the window.
5. **Tabs** that survive a restart, workspaces and split view.
6. **A general-purpose browser**, area by area, measured with the Web Platform
   Tests.

Further out, Aurora is meant to become a browser that belongs to its user, with
explicit permissions, decentralized identity (DIDs) and the AT Protocol. Those
are goals, not features.

## License

Mozilla Public License 2.0, Copyright 2024-2026 Aurora Contributors
