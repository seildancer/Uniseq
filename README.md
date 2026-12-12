<p align="center">
  <img src="promo/uniseq.svg" alt="Uniseq logo" width="120">
</p>

<h1 align="center">Uniseq</h1>

<p align="center">
  A local-first, Markdown-native, cross-platform note app for fast capture and durable knowledge.
</p>

<p align="center">
  Streams for daily writing. Pages for long-term structure. Plain files as the source of truth.
</p>

## Screenshots

### Streams

Use a journal for quick notes about your work, ideas, or hobbies, and a diary for personal reflections. In this work journal, `#Handoffs` marks what helped when sharing work across teams. Jot down follow-ups in the Scratchpad above the dated entries.

![Scratchpad with two follow-up notes above a tagged work journal and blurred diary entries](promo/streams.png)

### Pages and linked references

Open the Handoffs page to see tagged snippets from different days under Linked references. The release-notes bullet brings along its nested detail about what made the handoff clearer.

![Handoffs page with three linked journal snippets, including a bullet with its child](promo/pages.png)

### Supporting features

| Workspace search | Sync setup | AI Chat setup |
| --- | --- | --- |
| [![Workspace search results for release notes across pages and journals](promo/search.png)](promo/search.png) | [![Remote workspace setup with Uniseq Sync and Custom URL options](promo/sync.png)](promo/sync.png) | [![OpenAI connection panel beside the Handoffs page and its linked references](promo/aichat.png)](promo/aichat.png) |
| Find a journal entry or page by a phrase you remember. | Connect through Uniseq Sync or a custom URL. | Connect OpenAI and open AI Chat beside a note. |

## What Uniseq Is

Uniseq combines three ideas:

- Logseq-style daily capture
- Notion-style page hierarchy
- plain Markdown files as the permanent source of truth

with extra features:

- cross-platform support (tested in Windows and Android, Mac and IOS not built nor tested)
- sync across devices (supports builtin & custom solution)
- AI Chat with your notes

## Why Uniseq Exists

I used Notion as my main note app, but I also kept a sticky note widget on my phone because it was the fastest place to capture thoughts. Over time, more and more notes piled up in the widget, and I had to periodically move them into Notion. That extra step became friction.

I later tried Logseq and liked its daily note workflow, especially how small pieces of writing could accumulate naturally under linked topics. But not long after, logseq announced diverging into a DB version that handles reference system better, in the cost of losing markdown nativeness. 

While trying to understand why the migration was necessary I realized that if we give up block-to-block references and just keep block-to-page references, we can keep things simple and lightweight while not losing much functionality, as not many people use manual block embeddings. Manual block embeds/tags requires giving every block a UUID which makes references complex and adds artifacts that go against markdown native spirit. 

So Uniseq only allows block-to-page tags, but not page-to-blocks, making references unidirectional, hence the name Uniseq.

That is the core of Uniseq:

- capture quickly on a time axis (streams)
- organize gradually on a structure axis (pages)
- keep everything in files you still own without the app

## Mental Model

### Streams

Streams are where your notes start.

By default there are two streams - journal and diary. You can use the journal for projects and ideas, diary for thoughts and reflection (diary streams come with a blur feature).

### Pages

Pages are for durable knowledge.

They are where notes become intentional, organized, and reusable. Use them for project docs, topic pages, reference material, wiki-like structures, and anything you expect to revisit over time.

### References

Pages and streams are meant to work together.

Capture something quickly in a stream, link it to a durable page, and let that page collect related mentions over time. In practice, the workflow is:

1. Write quickly in a stream.
2. Reference important topics with `[[Page/Subpage]]` or `#Page/Subpage`.
3. Revisit the linked page when the topic becomes worth organizing.
4. Promote stable ideas into pages and page hierarchies.

This keeps capture lightweight without giving up long-term structure.

## Workspace Format

Uniseq is file-first by design. A workspace is just a folder with a few conventional roots:

```text
My Notes/
  pages/
    Projects.md
    Projects___Uniseq.md
    Writing___Ideas.md
  journals/
    2026_06_23.md
  diary/
    2026_06_23.md
  assets/
  uniseq/
```

Important details:

- `pages/` contains flat Markdown files. Hierarchy is encoded in filenames with `___`, so `pages/Projects___Uniseq.md` represents the page `Projects/Uniseq`.
- Streams live as top-level folders such as `journals/`, `diary/`, or any custom stream name you create. Each stream note is a dated Markdown file like `2026_06_23.md`.
- App state such as ordering and sync metadata lives under `uniseq/`.
- Notes stay readable and movable outside the app.

## Sync and AI

AI and sync are support layers, not the core product.

### Sync

- Sync is optional.
- The app can connect to the built-in Uniseq provider flow or a custom sync URL.
- The built-in solution is also opensourced [here](https://github.com/seildancer/UniseqSync)
- Sync is file-by-file, local-first, and conflict-aware.
- The custom backend contract is documented in [SYNC_SERVICE.md](SYNC_SERVICE.md).
- There is also a backend smoke-test checklist in [SYNC_SERVICE_SMOKE_TEST.md](SYNC_SERVICE_SMOKE_TEST.md).

### AI chat

[Explore the interactive AI Chat architecture diagram (Korean)](docs/ai-chat.html)

Ask a question without choosing a scope. Chat searches across the workspace regardless of which Page was open. Name a Page or click a citation to check the original passage. Ask "what happened after [2]?" to follow the topic of a specific citation from the previous answer.

- Connect your OpenAI API key in the app. It stays in device settings. OpenAI plans the search using your question, the local date and recent messages. The app searches the workspace locally with SQLite FTS5, Page links, hierarchy and dates. Diary is excluded. For comparisons it looks for plans and retrospectives around each period. Exact counts use when an outline was recorded.
- Answer generation can request two more local lookups. It receives recent messages, selected excerpts and applicable memory through OpenAI Responses. Planning and answers use `store: false`. The **Web** button allows web search for one message. A search may include information from the conversation or notes.
- **Semantic search** is optional and off by default. Enabling it allows regular chat to send the question and, in batches, all Page and Stream text except Diary to OpenAI for paid embeddings. A rebuildable SQLite cache in `uniseq/ai/.cache/` stores hashes and note vectors. It is excluded from Uniseq Sync. A different API key or workspace path requires fresh consent. Disabling the setting clears the local embedding cache.
- Regular chats sync through workspace files in `uniseq/ai/sessions/`. As part of planning, the selected model can suggest one exact line from your current message as a lasting preference or decision. The app validates the quote and saves it together with a completed answer. **Workspace memory** shows their source and lets you edit or forget them. Deleting a chat also removes its own saved statements. Notes in `uniseq/ai/memory.md`, including memory created by older versions, are managed separately.
- **Temporary** skips saved conversations, workspace memory and embeddings. Selected note excerpts and chat messages still go to OpenAI.
- **Keep both chats** in the sync conflict view restores the remote version and saves your local conversation as a separate copy.

## Current Status

Uniseq is still early and personal-use-driven.

- The current tested path is Windows and Android. (android app is in closed testing phase. Join this [google group](https://groups.google.com/g/lumberjackapp) and install from [play store](https://play.google.com/store/apps/details?id=com.seildancer.uniseq))
- The codebase includes Tauri desktop/mobile targets, but macOS and iOS are not verified in practice here.
- The app is designed for single-user personal knowledge work, not real-time collaboration.
- The file model and sync contract are intentional parts of the project, not temporary implementation details.

## Build From Source

### Prerequisites

- Rust toolchain
- Node.js and npm
- Tauri 2 system prerequisites for your platform

### Run in development

```bash
npm --prefix web install
cargo tauri dev
```

Tauri uses the web app from `web/` and starts Vite automatically on port `1420`.

### Tests

```bash
cargo test
npm --prefix web test
```

### Production build

```bash
cargo tauri build
```

If you only want to build the web bundle:

```bash
npm --prefix web run build
```

If you want to use the built-in Uniseq account flow during development, the web app reads these optional environment variables from `web/.env`:

```env
VITE_SYNC_ROOT_PREFIX=
VITE_SUPABASE_URL=
VITE_SUPABASE_PUBLISHABLE_KEY=
```

For local-only use, or for custom sync backends where you paste a bearer token manually, those variables are not required.

## Contributing

Issues and pull requests are welcome, especially around:

- PDF and attachment support
- Windows and Android workflows
- mobile polish
- macOS and iOS validation
- sync backend compatibility
- Markdown and file-model edge cases

If you are proposing a larger change, the project bar is simple: preserve the file-first model, keep behavior legible, and make capture or retrieval meaningfully better.

## Non-Goals

Uniseq is not trying to be:

- a database-first workspace
- a cloud-first collaboration product
- a complex block-identity system
- an automation-heavy productivity platform
