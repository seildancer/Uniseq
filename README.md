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

Jot down reminders in the Scratchpad and tag related journal notes with `#Handoffs`. Your diary stays blurred until you unlock it.

![Scratchpad above three journal entries tagged #Handoffs and a column of blurred diary entries](promo/streams.png)

### Pages and linked references

Open **Handoffs** to see the three tagged passages under **Linked references**. The release notes bullet includes its nested example. The separate note about Friday’s demo stays in the journal.

![Handoffs checklist above three linked journal passages, including a before-and-after example for Support](promo/pages.png)

### AI Chat

Choose a page or stream to set the scope of your chat. Here, AI Chat draws on the **Handoffs** checklist, two subpages, and three linked journal passages to suggest what’s missing.

![AI Chat showing “Let’s talk about Handoffs” and the question “Based on my linked journal entries, what’s missing from this checklist?”](promo/aichat.png)

### Search and sync

| Workspace search | Workspace sync |
| --- | --- |
| [![Search results for “release notes” across pages and a journal entry](promo/search.png)](promo/search.png) | [![Remote workspace setup with Uniseq Sync and Custom URL options](promo/sync.png)](promo/sync.png) |
| Find a phrase across pages and streams. | Use Uniseq Sync or a custom URL. |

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
- With sync enabled, your notes, attachments, Scratchpad, Page and Stream order, regular chats and workspace memory travel with the workspace. API keys, PIN settings and window layout stay on each device.
- If two devices edited a conversation offline, choose **Keep both chats** to keep the remote conversation and save your local version as a separate chat.
- The custom backend contract is documented in [SYNC_SERVICE.md](SYNC_SERVICE.md).
- There is also a backend smoke-test checklist in [SYNC_SERVICE_SMOKE_TEST.md](SYNC_SERVICE_SMOKE_TEST.md).

### AI chat

- Choose a Page or Stream scope when starting a chat. Each message uses the latest saved notes in that scope. Citation numbers belong to individual replies.
- In new chats, select a numbered citation to open the original passage. Uniseq checks that the passage still exists and can be identified uniquely in its source note.
- You bring your own OpenAI API key in the app UI.
- The key is saved in this device's app configuration directory and restored across restarts.
- Choose GPT-6 Luna (default) or GPT-6.1 Sol. Workspace memory updates use GPT-6 Luna.
- Requests use the OpenAI Responses API with response storage disabled.
- Regular chats are saved as local files, with their scope, messages and cited passage fingerprints. The generated prompt and note snapshot are omitted. Older scoped chats drop their snapshot on the next save.
- Private chats stay in memory only and do not enter saved chat history.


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
