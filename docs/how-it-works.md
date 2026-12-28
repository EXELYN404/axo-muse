# How Axo works

## Conversations

Every message is stored in IndexedDB (`axo` database: `sessions`, `messages`, `goals`). The left
drawer lists sessions grouped by day, renames each one from its first message, and deletes a
session together with its messages. Nothing leaves the device except the messages sent to the
model provider for the current turn.

## Modes

The composer's mode button opens a popover with six modes. A mode only changes the system
prompt the engine sends and the copy in the UI — the pipeline, streaming, approvals, and history
are shared.

| Mode | Purpose |
| ---- | ------- |
| Chat | Direct answers |
| Document | Editor-ready documents |
| Research | Sourced investigation, explicit about unknowns |
| Coding | Production-quality code, optional file writes |
| Slides | Slide-by-slide outline |
| Spreadsheet | Markdown tables and formulas |

## Streaming

`POST /v1/chat` returns `text/event-stream`. The engine emits `meta`, `tool`, `delta`,
`approval`, `artifact`, `error`, and `done` events. The UI accumulates `delta.text` with a single
rule set: echoed snapshots are ignored, cumulative snapshots replace the buffer, and everything
else appends. There is one assistant message per turn, never a duplicated one.

## Model routing

`axo-agent` keeps a FreeLLMAPI-style SQLite catalog (`.cache/axo.db`): `providers`, `models`,
`api_keys`, `requests`, `rate_limit_usage`, `rate_limit_cooldowns`, `routing_state`,
`settings`, `approvals`. It seeds 540 models across eight OpenAI-compatible providers
(Pollinations keyless, OpenRouter, Groq, Cerebras, Google AI Studio, Mistral, Together, NVIDIA
NIM) with encrypted keys and per-request usage. Four strategies pick the next model:

- `balanced` — weighted score of intelligence, speed, and recent health
- `smartest` — highest intelligence rank first
- `fastest` — lowest latency first
- `reliable` — fewest recent failures first

A provider without a key is skipped unless it is keyless, so a fresh install answers in
Zero-Setup mode. Rate-limit cooldowns are per provider, model, and key.

## Skills

`axo-skill-loader` builds an SQLite FTS5 index (`contentless_delete`, porter + unicode61) from
public sources: the `SKILL.md` trees of `anthropics/skills` (document and example plugins) and
community repositories, GitHub topics (`claude-skills`, `agent-skills`, `mcp-server`,
`skill-sh`), and the official MCP registry with cursor pagination. `SKILL.md` bodies are fetched
lazily into `.cache/fetched/` and folded back into the index. The engine searches it before each
turn and adds at most five matches to the system prompt. There is no "Skills & tools" button:
retrieval is automatic.

Measured latency: selective FTS5 queries over a 200,000-entry synthetic index stay under 10 ms
(`cargo test -p axo-skill-loader --release -- --ignored`); a query whose terms appear in every
row ranks the whole index and costs roughly 200 ms at that scale. The shipped index is built
from the sources above, so its size depends on what those sources publish. A first full crawl
produced 7,713 unique entries (21 from `anthropics/skills`, 649 from the MCP registry, the rest
from community repositories and GitHub topics) and answers a selective query in under 1 ms;
repositories that were renamed or mirrored are collapsed to one entry per skill.

## Approvals

In Coding or Document mode, when the model returns a fenced block tagged
`axo-file path=<relative path>`, the engine stages the write and emits an `approval` event with
the file path, line delta, and a preview. Nothing is written until the person presses
**Approve & write**. Execution mode in Settings (`Manual`, `Normal`, `Otomatis`) decides whether
read-only tools and writes need that confirmation.

## Projects

`axo-workspace` resolves a single workspace root and lists projects from it, skipping hidden
folders such as `.git` and `.browser-profile`. The Projects tab previews HTML in a sandboxed
frame, renders Markdown, downloads a single file, or zips a whole project.

## Project runner

The **Run** button in Projects runs a `.py` or `.js` file without a remote sandbox. Every run
follows the same sequence:

1. `POST /api/run/prepare` takes a per-project directory lock (`.axo/locks/<project>.lock`, stale
after 15 minutes), copies the visible project files into `.axo/runs/<run id>/`, and returns the
text snapshot. A second run of the same project is refused with `409` while the lock is held.
2. The engine is chosen per platform and file:

| Platform | Python | JavaScript / Node |
| ---------- | ------ | ------------------ |
| Windows desktop | Bundled Python embeddable (`runner/python/python.exe`) | Bundled Bun (`runner/bun/bun.exe`); plain JS also works through QuickJS |
| Android APK | Pyodide in the same WebView, fetched from jsDelivr on the first `.py` run and cached by the WebView | QuickJS WASM (bundled, about 0.5 MB) |
| Web / hybrid | Pyodide in a Web Worker | QuickJS WASM; WebContainers when `AXO_WEBCONTAINER_API_KEY` is set and the page is cross-origin isolated |

3. Native runs start through `POST /api/run/native` inside the run copy, with a cleared
environment (no API keys), no network promise, a 30-second timeout, output capped at 1 MB, and a
Stop call that kills the process. Browser runs execute in the page; `public/runtime/pyodide-worker.js`
fetches Pyodide only when a `.py` file runs, so the Android APK does not carry Python for people
who never use it, and `quickjs.worker.ts` runs in its own worker so Stop and timeout can terminate
it. WebContainers needs a commercial WebContainer API key and COOP/COEP headers.
4. `POST /api/run/finalize` saves the changed files back to the project or discards the copy and
releases the lock. Nothing in the real project changes before the person chooses **Save to
project**. Closing the panel, switching projects, or `pagehide` also discards the run and releases
the lock.

`GET /api/run/runtime` reports the platform, which native runtimes exist, and whether the
WebContainers opt-in is configured. `AXO_RUN_NATIVE=1` lets a Linux development build use its own
Python and Bun (`AXO_PYTHON`, `AXO_BUN`, or `PATH`); release builds use native processes only on
Windows. The Windows workflow stages the embeddable Python and Bun under `.build/runner/`, and
`src-tauri/src/engine.rs` points `AXO_RUNNER_RESOURCES` at that resource folder.

## Browser

`axo-browser` drives a local browser engine over the DevTools protocol with a persistent profile
in `workspace/.browser-profile`. The default engine is Obscura, a Rust renderer started as
`obscura serve --stealth`: it hides the automation signals that get headless Chromium blocked and
returns the same CDP surface, so a page loads, scrolls, and types exactly as before. When Obscura
is missing the engine falls back to headless Chromium. Frames come back as PNG data URLs from
`Page.captureScreenshot`; clicks, typing, keys, scrolling, and navigation are dispatched with
`Input.*` and `Page.navigate`, so the viewport is genuinely interactive and the browser keeps its
cookies between sessions.

Engine discovery order is `.build/obscura` (run `./scripts/fetch-obscura.sh`), then `AXO_OBSCURA`,
then `obscura` on `PATH`; Chromium likewise uses `AXO_CHROMIUM` and then common binary names.
`AXO_BROWSER_ENGINE=chromium` pins the fallback. The Windows installer ships Obscura beside the
app, Android has no engine binary and the Browser tab says so instead of failing silently, and the
badge in the Browser header names whichever engine drew the page. "Use This Page in Chat" puts
the page title and URL into the composer.

## Goals

Goals are local records with an open/done state. They are independent of conversations and are
meant as the short list of outcomes that shape what Axo suggests.

## Privacy

- The UI has no account system, no analytics, and no remote logging.
- API keys are encrypted at rest with AES-256-GCM using a local key file.
- The release check reads the public GitHub releases feed, fails silently, and never blocks the
  app.
