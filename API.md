# JSON interface

All operations use `omabib call METHOD` with one JSON object on stdin. On Linux that command needs fontconfig and freetype, and the window needs OpenGL, X11 and xcb; the installer names the apt, dnf or pacman packages for each and copies nothing when they are missing. The socket protocol is newline-delimited JSON:

```json
{"v":1,"id":1,"method":"search","params":{"query":"network","limit":8}}
```

A response echoes `v` and `id`, with either `result` or `error.message`. Search requests on one connection supersede earlier searches. `cancel` cancels that connection's active search generation. SQL progress handlers interrupt superseded work. Clients must discard stale results as well.

The window theme is not one of these operations. It is `theme` in `~/.config/omabib/settings.json` (`system`, `light`, `dark`, or `omarchy`), printed and changed with `omabib-settings`. A new config is `omarchy` when `~/.local/state/omarchy/current/theme/colors.toml` parses. An explicit `system`, `light`, or `dark` stays as written. The open window reloads that file when the theme directory is replaced, and uses `mode` when it is `light` or `dark`.

## Search and reading

| Method | Parameters |
|---|---|
| `search` | `query`; optional `project_id`, `include_other_projects`, `limit` (1–25), `cursor`, `author`, `year` (string), `entry_type`, `project_filter`, `label`, `sort` (`added_desc` or `citekey` for blank-query browsing) |
| `get_reference` | `id` (UUID or citation key); optional `include_metadata` (default true), `include_notes`, `include_attachments`, `project_id`, `include_other_projects`, `note_limit`, `note_cursor`, `note_chars`, `include_history` |
| `project_context` | `project_id`; optional `query`, `cursor`, `max_chars` (1,000–32,000; default 8,000) |
| `list_projects` | optional `cwd`; returns all projects and longest-root resolution, or explicit ambiguity |
| `status` | none |

Search metadata is compact; a note match includes its project identity. The `ranking` field names the bounded scoring strategy. Broad candidate sets are identified by `candidate_limited`. Refine a query rather than assuming every matching record is present in that ranked selection.

Blank-query browsing uses `citekey` order by default for API compatibility. `sort:"added_desc"` returns newest additions first using an index on the stored `created_at` timestamp, with ID as a stable tie-breaker. The popup selects this order by default and lets the user switch to citation-key order. Search terms still use relevance ranking.

`get_reference` returns source field values and a normalized editable BibTeX-family representation. Notes are opt-in. `include_history` explicitly asks for prior revisions and is CLI-only. Full original import text is retained in the database. It always includes `pdf_path` (an existing local PDF, or `null`); full attachment detail stays opt-in via `include_attachments`. Search hits carry `has_pdf` and `has_abstract`.

## Local Obsidian backlinks

These service calls are excluded from MCP. They never modify vault files or add vault data to a reference.

| Method | Parameters |
| --- | --- |
| `vault_config` | `{}` lists vaults from Obsidian on this computer with their paths and enabled flags. |
| `vault_configure` | `path` (registered vault directory), `enabled` (boolean). Saves this choice in the local Omabib config and returns the updated vault list. |
| `vault_backlinks` | `ref_id` (UUID or citekey), optional `refresh: true` to bypass the five-second scan interval. |

Backlinks include `configured` and `items`. Each result has `vault`, relative `path`, `title`, `kind` (note or canvas), `strength`, `matches` and `obsidian_url`. A file appears once even when several identifiers match. If `incomplete` is true, at least one vault or file could not be scanned or a scan limit was reached.

## Adding references

| Method | Parameters |
|---|---|
| `preview_entry` | `input`: a DOI, arXiv ID, HTTP(S) URL, several of those separated by whitespace/commas, or one raw BibTeX entry. Never writes. Returns a combined `bibtex` (for backward-compatible callers) plus `items`, one per recognized identifier: `input`, `recognized` (`doi`\|`arxiv`\|`url`\|`bibtex`), `bibtex`, `citekey` (a `family_word_year`-style hint; the saved key can differ on a collision or a merge), `title`, `authors`, `year`, `source`, `abstract_source`, `pdf_url`, `warnings`. Unrecognized tokens are skipped and reported in a top-level `warnings` array rather than failing the whole call, unless nothing was recognized. |
| `add_reference` | `input` (as above), `pdf_path` (an absolute local PDF), or both. With `pdf_path` alone, the PDF is identified as by `identify_pdf` and added only when the first candidate is `confident`, or when the PDF's own entry is the only candidate; otherwise the call fails and saves nothing. With `input` too, `input` names the reference and the PDF is attached to it, which is how a caller adds a candidate chosen from `identify_pdf` (pass its `bibtex` as `input` and its `source` as `source`, the provenance recorded for BibTeX input). The PDF is copied into managed storage as `pdfs/<citekey>.pdf` unless `copy_pdf` is false, which links the file where it is. Optional `project_id`, `download_pdf` (default true — downloads an open-access PDF when no `pdf_path` is given), `idempotency_key` (required through MCP). All network work (identification, abstract/PDF lookup, download, the copy) happens before any write lock is taken; import, PDF attachment and project linking then happen in one transaction — nothing is written if attaching a supplied `pdf_path` fails. An identifier matching an existing reference by DOI or compatible citation key fills it rather than duplicating it (`merged:true`). Returns `id`, `citekey`, `merged`, `conflicts`, `repairs`, `abstract_source`, `match_kind`, `attachment` (or `null`), `warnings`. |
| `identify_pdf` | `path`: an absolute local PDF; `online` (default true). Reads the first five pages with MuPDF and identifies the paper as Zotero's recognizer does: an `arXiv:` ID on page one, a DOI in the document properties (`doi`, `wps-articledoi`, or in `Subject`), DOIs printed on the first two pages, an ISBN (Open Library), then the title (the largest text above the abstract, or the properties' Title when the pages print it) on Crossref, Semantic Scholar, arXiv and Europe PMC. A record is `confident` only when the first pages print its title, and a title under 50 letters also needs the surname of one of the record's first two authors (both under 30 letters); Crossref records with the same title are told apart by the venue and year the PDF prints. The search stops at the first confident record, so most PDFs need one request. Returns `candidates`, each shaped like a `preview_entry` item plus `match_kind` and `confident`: a confident record first if found, then unconfirmed ones, then always an entry made from the PDF itself (`recognized:"pdf"`: its title, the properties' authors, its abstract). A record without its own abstract gets the PDF's (`abstract_source:"the PDF"`). Also returns `pages`, `fingerprint`, `existing` (the reference this exact file is already attached to, or `null`), `has_text`, `query_title`, `warnings`. `online:false` reads the PDF only. Page text is never stored or indexed; only titles, a surname and identifiers are sent. |
| `preview_doi` | `doi`; returns raw BibTeX from the DOI registrar, current conflicts, proposed citation keys and `saved:false`. Superseded by `preview_entry`, which also accepts arXiv IDs, URLs and multiple identifiers; kept for existing callers. |

`omabib add ID...` (CLI) calls `add_reference` once per identifier; `omabib add --pdf FILE` calls it with `pdf_path`; `omabib add --dry-run` calls `preview_entry` instead, and `omabib add --pdf FILE --dry-run` calls `identify_pdf`. `omabib zotero` calls `zotero_import` (`--dir`, `--link-pdfs`, `--no-groups`, `--no-notes`, `--no-projects`), and `omabib zotero --dry-run` calls `zotero_detect`. With no arguments it opens the desktop popup's add box, which does the same lookups interactively.

Use `omabib open 'omabib://pdf/<uuid>?page=4&hl=<highlight-uuid>'` to follow a PDF link. Both parameters are optional. Pages start at 1. A saved highlight takes precedence over the page when available. The CLI also accepts `omabib pdf open REF --page 4 --highlight UUID`, where REF can be a citekey. Other supported links are `omabib://ref/<uuid>`, `omabib://query/<percent-encoded-text>` and `omabib://add`.

`omabib open` shows or hides the window. On Omarchy, when `omarchy` is on `PATH`, the installer appends one block to `~/.config/hypr/bindings.lua` if the `-- omabib-keybind` marker is absent:

```lua
-- omabib-keybind
o.bind("SUPER + ALT + B", "Omabib", "omabib open")
```

A second install does not append it again. If the file already uses that chord and does not have the marker, the installer leaves the file unchanged and says so. A missing file is created with Omarchy's header comment and this block. Add does not show this key.

## Metadata and project writes

| Method | Parameters |
|---|---|
| `import_bibtex` | `bibtex` (up to 64 MiB), optional `source`, `idempotency_key` |
| `zotero_detect` | optional `path`: Zotero's data folder or its `zotero.sqlite`; without it, the folder Zotero's `prefs.js` names, else `~/Zotero`. Reads a copy of the database and writes nothing. Returns `found` (false, with a `message`, when no library is found and no `path` was given), `path`, `running` (Zotero holds its database open), `libraries` (the user's library and each group: `name`, `group`, `references`, `pdfs`, `pdfs_missing` (attached but not on this computer), `pdf_bytes`, `notes`, `annotations`, `citation_keys`), `projects` and `projects_own` (collections that would become projects, with and without groups), `standalone` (PDFs without a parent item), `other_files`, `loose_notes`. |
| `zotero_import` | optional `path` (as above); `pdfs`: `"copy"` (default) into `pdfs/<citekey>.pdf`, or `"link"` to Zotero's files; `groups`, `notes`, `projects` (default true). Each item becomes a BibTeX entry under its Zotero, Better BibTeX or Extra citation key and is imported as `import_bibtex` would (filling a matching reference rather than duplicating it); its PDFs are attached, its notes added as Markdown and its annotations as one note per PDF (provenance `zotero`), and its collections linked as projects. PDFs are copied (or hashed) before the write lock; everything else is one transaction. Omabib remembers the reference each Zotero item became and where each PDF went, so importing again skips them (and copies or hashes no PDF twice), adds only new items, notes, attachments and project links, and leaves out items whose reference was deleted in Omabib since. Progress is pushed to `chat_subscribe` connections as `{"event":"zotero","progress":{"what","done","total"}}`. Returns `references` (new), `merged` (matched a reference already in Omabib), `already` (brought over by an earlier import), `deleted` (deleted in Omabib since), `pdfs` (new attachments), `pdfs_missing`, `pdfs_copied`, `notes`, `projects` (new), `project_links` (new), `standalone`, `other_files`, `loose_notes`, `warnings`. One import runs at a time. |
| `upsert_reference` | one-entry `bibtex`; for edits, `id` and `expected_revision`; optional `source`, `idempotency_key` |
| `delete_reference_preview` | `id` (UUID or citation key); read-only. Returns exact ID/key, current revision, and counts of notes, attachment links, project links, and cached summaries. |
| `delete_reference` | `id`, `expected_revision`, `confirm_citekey`, `expected_notes`, `expected_attachments`, `idempotency_key`. Removes the reviewed reference and its library children in one transaction; keeps local PDF files. With sync configured, the deletion propagates. A changed revision or child count rejects the request. |
| `create_project` | `name`; optional `description`, absolute `roots` array |
| `update_project` | `id`, `name`, `description`, `roots`; replaces these project fields |
| `associate` | `ref_id`, `project_id`, optional `labels`; replaces the association's labels |
| `attach` | `ref_id`, absolute `path`; optional `file_type` (default pdf), `fingerprint` |

Import results include `repairs`, `duplicates_merged`, and one `items` entry per resulting reference. Repeated citation keys within the input and identical input entries consolidate automatically, filling missing fields and reporting conflicting values; distinct DOIs prevent merging. Unambiguous missing field commas and repeated fields are repaired. Original import text is retained.

Imports are transactional. Known DOI identity and compatible citation-key records are reused; missing fields are filled, conflicting values are reported and preserved. Distinct identifiers do not merge just because keys collide. Renamed incoming cross-reference keys are adjusted. Missing dependencies make bibliography export fail explicitly.

Attachments are pointers, not file copies. Missing paths remain visible and can be relinked by adding a corrected path. No fingerprint is calculated implicitly.

## Notes

`add_note` requires `ref_id`, explicit `project_id` (UUID or null), `body` and `provenance`. Optional `labels` is an array of strings; `evidence` is a string. `update_note` requires the note `id` and `expected_revision` instead of a new reference ID. Updates preserve the previous snapshot in `note_revisions` and cannot silently overwrite a later revision.

`delete_note_preview {id}` returns the note's reference, project, revision, excerpt, and image presence without writing. `delete_note {id, expected_revision, confirm_ref_id, idempotency_key}` removes only that note, its image clip, revision history, and search row in one transaction. A stale revision or mismatched reference rejects the request. Both are MCP tools.

Supply all note fields being retained when updating. Note bodies are limited to 64 KiB. Use `idempotency_key` for retried writes; MCP requires that parameter. Adding a project-specific note also associates the reference with that project.

## Text highlights

Highlights are text on a PDF page. They belong to the library, not to a project, and they are not notes. Search does not return them, and `get_reference` does not include them. The PDF file is never written.

| Method | Parameters |
|---|---|
| `list_highlights` | Optional `ref_id` (UUID or citation key). Omit it for the whole library. Optional `limit` (1–100, default 50) and `cursor` (the previous `next_cursor`). |
| `add_highlight` | `ref_id`, `attachment_id`, `page` (1-based), `rects` (one `[x0, y0, x1, y1]` box per line, in PDF points from the top left), `quote`; optional `color` (`yellow`, the default, `red`, `green`, `purple` or `blue`). |
| `update_highlight` | `id`, and `color`, `comment`, or both. `color` is `yellow`, `red`, `green`, `purple`, or `blue`. The boxes, the quote, and `created_at` stay. |
| `delete_highlight` | `id`. Removes that highlight. |

`list_highlights` returns `highlights` and `next_cursor` (`null` on the last page). Each item has `id`, `ref_id`, `citekey`, `attachment_id`, `page`, `quote`, `color`, `comment`, `created_at`, `updated_at`, and `stale`. Newest `updated_at` comes first, then `id` descending. `stale` is true when that attachment's fingerprint is missing or no longer matches the PDF the boxes were taken from; the row stays. Quote and comment are capped at 8 KiB. The color names are only colors.

Windows subscribed with `chat_subscribe` receive `{"v":1,"event":"highlights","ref_id":"…","attachment_id":"…"}` after a local highlight change. A synced batch can send `{"v":1,"event":"highlights","reload":true}`. Reload `pdf_highlights` for the matching attachment or the active PDF on reload.

`add_highlight` and `update_highlight` return the stored highlight, including `rects` and `source_sha256`. `delete_highlight` returns `id` and `deleted: true`. All four are `omabib call` operations and MCP tools. `delete_highlight` is marked destructive, as `delete_note` is.

## Export and backup

- `export_bibtex`: `ids` or `project_id`; includes crossref/xref/xdata dependencies and returns `bibtex` plus `count`.
- `export_notes`: `ids` or `project_id`, optional `include_other_projects`; returns Markdown with reference, project, provenance, evidence and note/revision identifiers.
- `backup`: a new destination `path`; never overwrites an existing file.

For large exports, redirect CLI output to a file rather than loading it into an agent conversation. Public interfaces operate on stable UUIDs; citation keys remain convenient human-facing selectors.

## Sync and PDF operations

| Operation | Parameters and behavior |
|---|---|
| `sync_status` | Read-only. Returns whether storage is connected and the library has joined it, provider and location, state (`off`\|`idle`\|`syncing`\|`offline`\|`auth`\|`full`\|`error`), message/progress, last success, pending changes, conflicts, known devices, and local/cloud-only PDF counts. |
| `sync_providers` | Read-only. Returns rclone availability/version/config path, configured advanced remotes, and the Drive, Dropbox, OneDrive, folder and advanced choices. Drive is unavailable until an Omabib Google client ID is built in or supplied through `OMABIB_GOOGLE_CLIENT_ID`. |
| `sync_connect` | `provider`: `drive`, `dropbox`, `onedrive`, `folder`, or `rclone`. Folder also requires absolute `path`; advanced rclone requires `remote`. Folder/advanced connections finish immediately. Cloud connections need rclone 1.56 or newer and fail at once with a message naming the version otherwise; they start browser authorization; poll `sync_status.connecting` or subscribe for status events. Connecting does not yet join or create a library. |
| `sync_connect_cancel` | Cancels an authorization in progress. |
| `sync_inspect` | Read-only after connecting. Reports whether an Omabib library exists in that storage, with record/PDF counts and recent devices. When a library exists, `can_resume` indicates whether its ID matches the disconnected library. A failed read or a missing library marker alongside existing device records or snapshots returns an error. |
| `sync_start` | `mode`: `new`, `join`, `merge`, or `replace`. `new` initializes storage from this computer. When `can_resume` is true, `merge` resumes the previous device and syncs queued edits and deletions. Choose `merge` or `replace` even when no references remain. Otherwise, `join` and `merge` load the remote snapshot and `merge` also uploads local-only records. `replace` discards local records and loads the shared library. Returns current sync status. |
| `sync_now` | Flushes local edits, uploads immutable batches and files, downloads and applies other devices' batches, and returns `sent`, `received`, `deferred` (PDF uploads waiting for matching local files), source devices, changed reference/note IDs and conflict count. If another sync owns the lock, returns `already_running:true` without changing its status or progress; otherwise `already_running:false`. |
| `sync_conflicts` | Read-only. Returns unresolved duplicate, note-copy and delete/edit conflicts. |
| `sync_resolve` | `id`, `action`. Actions depend on kind: `keep_both`, `keep_this`, `keep_other`, `restore`, or `dismiss`. Restoring a deletion creates new records that sync and returns `ref_id`. The records and conflict removal commit together. Saved clip bytes stay local until restoration and are omitted from `sync_conflicts` responses. |
| `sync_download_all` | Downloads every PDF represented locally only by a sync placeholder. Returns downloaded count and failures. |
| `sync_disconnect` | Disconnects storage and retains local sync history. Edits remain queued locally until the user resumes the same library with `merge` or starts another sync configuration. |
| `sync_nudge` | Requests a background cycle and returns status; used when the window opens. |
| `get_pdf_text` | Read a local PDF by `ref_id` (UUID or citekey), optionally `attachment_id`. Supply a 1-based `start_page` (default 1) and `limit` (1 to 20 pages, default 5). Returns `ref_id`, `attachment_id`, `page_count`, `pages` with `page` and `text`, and `next_page` (null at the end). Additional pages stop at 48,000 bytes of text. The first page is always complete. No downloads or OCR. |
| `get_pdf` | `ref_id`; optional `download` (default true). Returns a locally readable `path` to a PDF: an existing attachment (`source:"local"`), one downloaded and checksum-verified from configured sync storage (`"cloud"`), or (unless `download:false`) a freshly downloaded open-access copy from the reference, arXiv, OpenAlex, or Semantic Scholar (`"downloaded"`). Returns a path, never PDF text. |
| `add_pdf` | Required `ref_id` (UUID or citation key), absolute `path`; optional `idempotency_key`. Returns the stable attachment `id`, reference ID and path. |
| `pull_pdf` | Either `attachment_id` to download and verify its file from configured sync storage, or `ref_id` and HTTPS `url` for a download. Optional `idempotency_key` for URL attachment writes. Returns attachment ID/path. |
| `remove_pdf` | Required `attachment_id`, optional `idempotency_key`. Unlinks only; `file_deleted` is false. |
| `get_attachment` | CLI-only lookup by attachment `id`. |

`add_pdf`, `pull_pdf`, `remove_pdf`, `get_pdf` and `get_pdf_text` are also MCP tools. Use `get_reference` with `include_attachments:true` to discover attachment IDs, or its always-present `pdf_path` when only a path is needed. Managed PDFs are stored locally as `pdfs/<citekey>.pdf`, with a short content-hash suffix only on a genuine name collision. Sync stores readable names under `Omabib/pdfs/`; attachment metadata carries the checksum and remote name. A pull preserves the attachment UUID and verifies the downloaded PDF against its SHA-256.

The live SQLite database is never copied to sync storage. Each device writes immutable change batches and its own manifest. Records merge by per-field hybrid logical clocks; conflicting note bodies retain a second note for review, delete/edit conflicts can be restored, duplicate DOIs remain separate and are flagged, citekey collisions receive deterministic suffixes, and same-name projects converge through aliases. Chats and note revision history remain local.

### Metadata and abstract enrichment, and opening

- `open_target {id}` resolves an existing PDF, HTTP(S) URL, or DOI URL, without launching it.
- `lookup_metadata {id}` returns up to five ranked online candidates with `fields`, `additions`, `conflicts`, `source`, `needs_abstract`, and (once found) `abstract_source`; top-level `id` and `expected_revision` identify the unchanged reference. For an identifier match (not a broad title search), a missing abstract and open-access PDF link are looked up automatically — trying the primary record (Crossref/DataCite), then OpenAlex, then Semantic Scholar, then Europe PMC — so a caller doesn't need a second round trip.
- `supplement_metadata {id, doi}` re-runs that same abstract lookup by exact DOI (or the DOI an arXiv ID infers into) for a selected candidate. Returns `fields`, `source`, `gateway` (which service supplied it, or `"none"`), and a `warning` when nothing was found. Never mixes in title-search results.
- `lookup_abstract {id}` previews an abstract for one reference that already has an exact DOI or arXiv identifier — the single-reference version of what `enrich --abstracts` loops over. Returns `abstract`, `source`, `expected_revision` (all `null`/absent-safe when nothing was found), without writing.
- `missing_abstracts` (CLI-only) lists references with no abstract yet (`id`, `citekey` pairs, optional `limit`, default/cap 5,000/20,000) plus a `total` count. Used by `enrich --abstracts` rather than a direct database read, so it always sees the exact database the service itself is writing to.
- `apply_metadata {id, expected_revision, fields, source, idempotency_key?}` fills only empty fields, keeps IDs/keys/notes/attachments, rejects stale revisions or DOI collisions, and updates the search index. Pass the reviewed candidate's additions and provenance. None of these operations is automatically invoked during search.

`omabib lookup REFERENCE` invokes `lookup_metadata`; `omabib enrich --abstracts [--limit N] [--dry-run]` loops `missing_abstracts` → `lookup_abstract` → `apply_metadata` across the library, about one request per second, resumable since already-filled references are skipped on a rerun. These operations are available through the JSON CLI; existing compact MCP tool discovery is unchanged (now 12 tools: the original 10 plus `get_pdf` and `add_reference`).

## Visual notes

`add_visual_note` (JSON/CLI) atomically creates a note and stores a PNG clip of a PDF page. Parameters: `ref_id` (UUID), explicit `project_id` (or null), `body` (may be empty), `provenance`, `source_pdf` (a PDF attached to the reference), `page` (1-based), optional `labels`/`evidence`/`idempotency_key`, and either `rect_pt` or `image_path`. With `rect_pt` (`{x, y, width, height}` in PDF points from the page's top-left corner, at least 1pt each) the service renders the region from the PDF with MuPDF at 216 dpi and stores the rectangle with `"unit":"pt"`; this is what reader tabs send. The older form passes `image_path` (an absolute PNG path) and a screen-pixel `rectangle`. Either way the PNG must be at most 8 MiB and 32 million pixels, and the source PDF must be attached to the reference. Reusing the same request key returns the saved note without rendering or reading the image again.

Notes returned by `get_reference` include optional compact `image` metadata. `get_note_image {note_id, project_id}` checks note scope and returns metadata plus base64 PNG `data` via JSON. MCP returns metadata as text and PNG as an `image` block. `update_note` edits commentary without altering the image. SQLite backups contain image bytes; sync stores clip PNGs by content hash.

`find_reference_by_pdf` (JSON/CLI, read-only) accepts `path`, resolves it canonically, and returns `ref_id` only for exactly one matching PDF attachment. Uses a partial attachment-path index; missing and ambiguous matches return errors.

`get_alphaxiv_overview` accepts a reference `id` for a modern arXiv paper. It returns a cached, source-labelled Markdown overview when available, otherwise fetches the first-party AlphaXiv overview with a 12-second timeout and stores it under the reference. A 404 returns `available:false`; other retrieval errors leave the cache unchanged. The operation is also available as an MCP tool. Cached overviews sync with the reference library.

`render_math` (JSON/CLI, no library access) renders LaTeX math for the UI's Markdown notes and overviews. It accepts `items` (at most 200 of `{tex, display}`), `color` (`#rrggbb`), `size_px` (6–72) and optional `scale` (1–4, default 2). Each item returns `{key, path, width, height}` for an SVG in `$XDG_CACHE_HOME/omabib/math/` (width and height in logical pixels; the file is `scale` times larger), or `{key, error}` for TeX that doesn't convert or lay out. Formulas are converted with mitex and typeset by Typst with its bundled fonts; results, including errors, are cached by TeX, mode, color, size and scale. Inline formulas are padded so they sit on the text baseline under `vertical-align: middle`.

`pdf_open` (JSON/CLI, read-only) opens a reference's PDF for a reader tab: `ref_id`, optional `attachment_id` (must be a PDF attachment of that reference) and `download` (default true; otherwise the first local PDF, one downloaded from sync storage, or an open-access copy found like `get_pdf`). It returns `doc_id`, `path`, `source`, `attachment_id`, `page_count`, `pages` (`{x0, y0, w, h}` in points), the PDF `title`, and a flat `outline` of `{title, level, page, uri}`. The `doc_id` changes when the file changes; the other `pdf_*` operations refuse a stale or unknown `doc_id` with "open it again".

`pdf_render` (`doc_id`, 1-based `page`, `scale`) renders a page to PNG in `$XDG_CACHE_HOME/omabib/pages/<doc_id>/` and returns `{path, width, height, scale, links}`. Scales snap to quarter steps between 0.25 and 8 so zooming reuses cached pages; the cache is capped at 500 MB. `links` are `{rect, page, uri}` with rectangles in points (`page` for internal links, `uri` for web and mail links). `pdf_text` (`doc_id`, `page`) returns `words` as `[text, x0, y0, x1, y1, block, line]`. `pdf_search` (`doc_id`, `query`) returns `hits` of `{page, rects}`, at most 500, with `total` and `truncated`. `pdf_highlights` (`ref_id`, `attachment_id`) returns `{highlights}` for the reader to draw: `id`, `page`, `rects`, `quote`, `color`, and `comment`, and only when that attachment's fingerprint still matches the file the boxes were taken from. MuPDF runs on one service thread that keeps up to 8 documents open. The PDF file is not changed.

## Chat

Chats with Claude Code or Codex about one reference, run by the service. JSON/CLI only; the agents themselves reach the library through `omabib mcp`.

| Method | Parameters |
|---|---|
| `chat_start` | `ref_id` (UUID or citation key); optional `agent` (`claude`, the default, or `codex`), `project_id`, `model`, `effort` (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max` or `ultra`; absent or empty uses the agent's default). Creates the chat; no process starts until the first message. Returns `{chat, events}` like `chat_get`. |
| `chat_list` | `ref_id`. Returns `chats`, newest first: `id`, `ref_id`, `project_id`, `agent`, `agent_label`, `title`, `created_at`, `updated_at`, `busy`, `status`, `resumable`, `model`, `effort`, `event_count`. |
| `chat_models` | `agent`. Returns `models` (`id`, `label`, `efforts`, `default_effort`) and `default` (`model`, `effort`: what the agent uses without a choice, when its config says). Codex's come from `codex debug models` (listed models only, in Codex's order) and `config.toml`; Claude Code's are its aliases and `settings.json`'s `model`. Cached for ten minutes. |
| `chat_set_model` | `chat_id`, `model`, `effort` (null or empty for the default). Applies from the next message: Codex passes `-m` and `model_reasoning_effort`; a running Claude Code process started with other choices is restarted on the same session with `--model` and `--effort`. Returns `{chat_id, model, effort}`. |
| `chat_get` | `chat_id`; optional `after_seq`. Returns `chat` (as above, plus `draft`, the reply streaming right now, and `pending_approvals`) and stored `events` of `{seq, kind, data, created_at}`. |
| `chat_send` | `chat_id`, `text`; optional `selection` (`{page, text}`, sent as a quoted passage) and `clip` (`{page, rect_pt:{x,y,width,height}, source_pdf?}`, rendered from the reference's PDF and sent as an image). Refreshes the chat's context file, stores the `user` event and starts the turn; returns `{seq}`. One turn at a time per chat. |
| `chat_cancel` | `chat_id`. Interrupts the running turn (Claude Code: an interrupt request, Codex: SIGINT; either is stopped outright after 8 seconds) and denies pending approvals. |
| `chat_approve` | `chat_id`, `request_id`, `allow` (boolean). Answers a pending approval once. |
| `chat_delete` | `chat_id`. Stops its agent, denies pending approvals, deletes the chat, its events and its folder. |
| `chat_resume_command` | `chat_id`. Returns `argv`, `cwd` and `title` for continuing the session in a terminal (`claude --resume` / `codex resume`, with the chat's model and effort) with an MCP config that has no approval queue. Needs a started session. |
| `chat_permission_request` | `chat_id`, `tool`, `input`, `source`. Used by `omabib mcp` inside a chat: records an `approval` event and blocks until `chat_approve`, a cancel, or ten minutes (deny). Returns `{allow, message}`. |
| `chat_subscribe` | none. On this connection, pushes every chat event as a line `{"v":1,"event":"chat","chat_id","seq","kind","data"}` until the connection closes. |

Event kinds: `user`, `session` (agent, version, model), `assistant` (`text`), `tool_call` (`id`, `name`, `input` with long strings shortened), `tool_result` (`id`, `output` up to 4 KB, `is_error`), `approval` (`request_id`, `tool`, `input`, `source`), `approval_result` (`request_id`, `allow`, optional `reason`: `expired`, `cancelled`, `deleted`), `turn_end` (`interrupted`, `is_error`, `usage`, and for Claude Code `session_cost_usd`), `error` (`message`) and `note`. Pushed only, with `seq:null`: `delta` (`text`, the streaming reply) and `status` (`status`: `thinking`, `writing`, `tool`, `approval` or `idle`; `busy`).

When `omabib mcp` runs with `OMABIB_CHAT_ID` set, every tool with `readOnlyHint:false` except `get_pdf` and `get_alphaxiv_overview` first asks `chat_permission_request`; a denial returns a tool error and the write never runs. With `OMABIB_CHAT_AGENT=claude` it also offers `chat_permission`, Claude Code's `--permission-prompt-tool`, which answers `{"behavior":"allow","updatedInput":…}` or `{"behavior":"deny","message":…}` from the same queue. `delete_reference_preview` reports `chat_count`, and `delete_reference` returns the deleted `chats_deleted` IDs.
