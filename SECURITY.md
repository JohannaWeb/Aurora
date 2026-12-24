# Security Policy

Aurora is an experimental browser engine. It is **not hardened for hostile
content** and should not be used to browse untrusted sites or to process
untrusted HTML/JavaScript where a compromise would matter.

This document describes what is in scope, what isn't, and how to report an issue.

## Supported Versions

Aurora is pre-1.0 and has no maintained release branches. Only the latest
commit on `main` (and the latest published `aurora-engine` crate version) is
supported. Fixes land on `main`; there are no backports.

| Version            | Supported |
| ------------------ | --------- |
| `main`             | ✅        |
| latest `0.x` crate | ✅        |
| anything older     | ❌        |

## Reporting a Vulnerability

**Please do not open a public issue for security problems.**

Report privately through GitHub's private vulnerability reporting:
<https://github.com/JohannaWeb/Aurora/security/advisories/new>

Include, where possible:

- the Aurora commit or crate version;
- how Aurora was used (the `aurora` binary, headless screenshot, or the
  embedding API) and which `Capabilities` were granted;
- a minimal HTML/JS reproducer or URL;
- what happened and what you expected (crash, capability bypass, file read,
  memory corruption, etc.).

Aurora is maintained by one person, so response times are best-effort.
Expect an acknowledgement within about a week. Fixed issues are disclosed in a
GitHub Security Advisory once a fix is on `main`. Credit is given unless you
ask otherwise.

## Security Model

Aurora's main security boundary is its **capability model**. The
`aurora::Capabilities` given to a page decide what it can reach outside the
engine:

| Capability                         | Grants                                          |
| ---------------------------------- | ----------------------------------------------- |
| `network(true)`                    | outbound `http://` and `https://` requests      |
| `workspace_root(path)`             | `file://` reads below `path`, symlinks resolved |
| `unrestricted_local_files(true)`   | every `file://` read the user can do            |

**Nothing is granted by default.** `Capabilities::default()` and
`Capabilities::sandboxed()` deny both network and local files;
`Capabilities::all()` grants everything.

The `aurora` binary always grants network access. It grants local files only
with `--allow-workspace-read`, `AURORA_ALLOW_WORKSPACE_READ` or `--fixture`, and
then **without a root directory**: a page opened that way can request any file
the user can read.

### Web origin rules

Inside those capabilities, Aurora enforces part of the web's own security model:

| Rule | State |
| --- | --- |
| Same-origin policy between frames | Enforced: frames with an opaque origin (`sandbox`) can't reach their parent. Cross-origin iframe documents don't load at all |
| CORS for `fetch()` and `XMLHttpRequest` | Enforced, including after redirects |
| Mixed content | Insecure scripts, styles, fonts, frames and `fetch()` are blocked on secure pages. Images and media are not |
| Cookies | `Secure`, `HttpOnly`, `Domain` and `Path` apply, and a site can't set cookies for a public suffix such as `co.uk`. `SameSite` is not enforced, and third-party cookies are not blocked |
| `localStorage` | Separate for each origin |
| `X-Frame-Options` | Enforced for iframes |
| Content Security Policy | Not enforced for pages. Iframes whose response has a CSP are refused |
| Subresource Integrity, `Referrer-Policy`, `nosniff` | Not enforced |

These rules are new and have not been audited.

### In scope

We especially want reports of:

- **Capability bypasses**: a page reaching the network or the local
  filesystem without the corresponding capability, e.g. through subresource
  loads, redirects, `data:`/`file:` URL tricks, script-initiated fetch/XHR, or
  any code path that skips `authorize_url` (`src/fetch/capability.rs`).
- **Origin bypasses**: a page reading another origin's responses, cookies,
  storage or frames where the table above says the rule is enforced.
- **Memory safety bugs in Aurora-owned code**: `unsafe` blocks, the V8 ↔ DOM
  bridge (`src/js_v8/`), handle/pointer lifetime errors, use-after-free
  reachable from page script.
- **Memory safety bugs in media handling**: Aurora's use of FFmpeg, its Media
  Source Extensions parsing, and audio and video buffers.
- **Path traversal or arbitrary file access** through `file://` handling,
  fixtures, screenshot output paths, or CLI arguments derived from page
  content.
- **Crashes or panics reachable from page content** that could plausibly
  be escalated beyond a denial of service.
- **Bugs in Aurora's patches to the vendored crates** (`blitz-dom`,
  `blitz-paint`, `stylo`, `fontique`); see the patch series in `scripts/patches/`.

### Out of scope / known limitations

These are known gaps, not vulnerabilities. Please don't report them unless you
have found something that goes beyond them:

- **No process isolation or OS sandbox.** V8, layout, and paint all run in a
  single process with the user's privileges. There is no site isolation.
- **The origin rules listed as not enforced above**, such as CSP and
  `SameSite`. Within the granted capabilities a page can also send requests to
  any address, including ones on the local network.
- **Recordings contain secrets.** `AURORA_RECORD` writes cookies and full
  responses to disk. Profiles in `~/.local/share/aurora/` are not encrypted.
- **Partial/stubbed Web APIs.** Many DOM/BOM APIs are compatibility shims that
  may behave incorrectly. Spec deviations are bugs, not security issues, unless
  they break the capability boundary.
- **Denial of service** from heavy pages, infinite loops, or resource
  exhaustion (CPU, memory, GPU).
- **Vulnerabilities in upstream dependencies** (V8, FFmpeg, Stylo, Vello,
  wgpu, reqwest, rustls, etc.). Please report those upstream. Do tell us if Aurora
  pins an affected version or uses a dependency in an unsafe way.

## Hardening Roadmap

Planned work toward a stronger boundary (goals, not current guarantees):
finer-grained capabilities (JS execution, storage), CSP and `SameSite`,
DID-based identity for capability grants, and process-level sandboxing of the
content engine.
