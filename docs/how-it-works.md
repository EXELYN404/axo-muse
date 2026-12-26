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

`axo-agent` keeps a FreeLLMAPI-style SQLite catalog: `providers`, `models`, `api_keys`,
`requests`, `rate_limit_usage`, `rate_limit_cooldowns`, `routing_state`. Four strategies pick the
next model:

- `balanced` — weighted score of intelligence, speed, and recent health
- `smartest` — highest intelligence rank first
- `fastest` — lowest latency first
- `reliable` — fewest recent failures first

A provider without a key is skipped unless it is keyless, so a fresh install answers in
Zero-Setup mode. Rate-limit cooldowns are per provider, model, and key.

## Skills

`axo-skill-loader` builds an SQLite FTS5 index from public skill and MCP sources
(`anthropics/skills`, community skill repositories, and the MCP registry). The engine searches
it before each turn and adds the best matches to the system prompt. There is no "Skills & tools"
button: retrieval is automatic.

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

## Browser

`axo-browser` drives a local headless browser with a persistent profile. Frames come back as
PNG data URLs; clicks, typing, keys, scrolling, and navigation are forwarded to the live page, so
the viewport is genuinely interactive. "Use This Page in Chat" puts the page title and URL into
the composer.

## Goals

Goals are local records with an open/done state. They are independent of conversations and are
meant as the short list of outcomes that shape what Axo suggests.

## Privacy

- The UI has no account system, no analytics, and no remote logging.
- API keys are encrypted at rest with AES-256-GCM using a local key file.
- The release check reads the public GitHub releases feed, fails silently, and never blocks the
  app.
