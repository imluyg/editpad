<div align="center">

# Editpad

**Lightweight text editor · Rust + iced custom rendering · smooth on large files · Chinese IME capable**

[简体中文](README.md) | **English**

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE-APACHE)
![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-0078D6)
![Rust](https://img.shields.io/badge/rust-stable-DEA584?logo=rust)

<img src="docs/assets/screenshot-dark.png" width="820" alt="Editpad — dark theme, Rust syntax highlighting, tab bar and status bar">

A windowed notepad built from scratch in Rust: multi-tab, session snapshot restore, and a custom virtualized editor, polished for large logs, Chinese input, and everyday text editing.

</div>

> **Documentation policy**: [`README.md`](README.md) (Chinese) is the authoritative
> document and is updated with every commit. This English file is a condensed
> mirror, refreshed at release time — where the two disagree, the Chinese one wins.

## Highlights

- **Large files** — rope storage + background streaming load + viewport-virtualized rendering, so multi-megabyte logs cost about the same per frame as a few-KB file, and the UI stays draggable while a load is in progress;
- **Chinese-friendly** — system IME inline composition (underline, following text yields, cursor advances with the composition), CJK double-width alignment layered on real glyph metrics, so the cursor, clicks, and selection never drift;
- **Never lose work** — closing a dirty window asks nothing: snapshots are flushed write-ahead and it exits directly, and the last session is restored as-is on next launch; a runtime heartbeat does incremental backups, so a crash loses at most one interval;
- **Every key rebindable** — every action can be remapped in Settings; the `Ctrl+E` command palette reaches any command by fuzzy search, and pressing `F4` on a palette row binds a key to that command right there (no detour through Settings);
- **Portable distribution** — a single exe; config and snapshots are **not** next to the exe: they are isolated by the exe's location under `%APPDATA%`, so multiple copies don't interfere with one another.

## Quick Start

Environment: Windows 10/11 + Rust stable (toolchain locked by `rust-toolchain.toml`)
**+ Windows 10 SDK** — `crates/app/build.rs` calls the SDK's `rc.exe` to compile the
exe's version resource and icon, so `rustup` + MSVC Build Tools alone are not enough
(a machine without the SDK fails at build time with `找不到 rc.exe`).

```powershell
cargo run --release          # run
cargo test --workspace       # full test run (core unit tests + app-layer tests + fuzz differential)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt                    # format (rustfmt.toml)
./package.ps1                # release packaging: build → stage → zip → SHA256
```

Large-file acceptance: **the sample is not in the repo** (`dev-assets/` is gitignored), so generate it once first:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\gen-bench-log.ps1   # generate a log sample
```

Then open the generated log sample — the UI stays draggable during loading and the progress bar advances in real time; once it opens, scrolling and editing stay smooth. Open `.rs` / `.py` / `.md` files to see syntax highlighting.

## Features

- **Editing**: open / edit / save (atomic write: temp file + rename), undo / redo (rope structure shares snapshots), the full cursor-navigation set with Shift selection, word navigation and word deletion, mouse click positioning / drag select / double-click word / triple-click line / scroll-wheel scrolling, bookmarks, column (rectangular) editing, smart indent on Enter and Tab/Shift+Tab block indent, Insert overwrite mode, line operations (move up/down, duplicate, delete, merge, split, reverse, sort, dedupe, delete empty lines), case and capitalize conversions, trim leading/trailing whitespace, line comment, Tab↔space conversion, insert date/time, auto-closing brackets while typing (typing `(` yields `()` with the caret between them, a following `)` steps over rather than doubling, and one Backspace then removes the whole pair; Settings → Appearance, **off by default**, and never applied in column-block, multi-caret, overtype or IME-composition states)
- **Find & locate**: find / replace (debounced background scan), regex mode (capture groups + `$1` references), whole-word matching, highlighting of all in-viewport matches + live count, Find All results panel, bookmark the hit lines / copy all hit lines, go to line (accepts `line:column`), bracket-pair jump, recent files (cursor position remembered)
- **Chinese input**: the system IME works; the pre-edit string is shown inline — composition is underlined at the cursor, text after the composition point yields, and with wrap on the underline continues segment by segment across wrapped rows, while the candidate box follows the cursor rectangle; a CJK double-width column map is layered on real glyph layout, the column model serving only as a fallback for unshaped lines
- **Large files**: ropey document model (O(log n) edits); background-thread streaming load + encoding detection (UTF-8/BOM, UTF-16LE/BE, GBK fallback); custom virtualized rendering — layout and highlight only for the visible lines; syntect line-by-line lazy highlighting: a checkpoint-style state machine supports random viewport access, edits invalidate only the state after the change, and large jumps first show an approximate coloring immediately before the precise pass replaces it
- **Viewing**: automatic syntax coloring by extension (unknown types take the plain-text fast path), embedded mini-syntaxes for Log/TOML/Dockerfile/PowerShell, content sniffing plus the bundled first-line matchers for extensionless files, a status-bar syntax name you can click to override it, Markdown preview panel, one-click JSON validation and formatting, invisible-character marks, light/dark themes (highlight colors are rebuilt with the theme), body font-size scaling (10–48px), soft wrap (word-boundary-preferred wrapping)
- **Text tools**: Base64 / URL encode-decode on the selection, MD5 / SHA-256 digests (zero third-party deps, pinned by standard test vectors), full-width ↔ half-width conversion (the selection if there is one, otherwise the whole file; spaces and indentation are never touched), spacing between CJK and Latin text, half-width punctuation to full-width (only the six marks whose left neighbour is CJK; numbers, file names and code stay as they are), alignment by delimiter (pipes, equals signs or colons are detected automatically: every column is padded to its widest cell, blank lines group tables so two side-by-side tables do not widen each other, line endings and indentation are preserved, and operators like `==` or a URL's `://` are never treated as separators), conversion to a Markdown table (CSV / TSV / pipe-separated lines become a GFM table in one step: the delimiter row is added, columns are padded by display width and in-cell pipes are escaped; an existing table or text without a delimiter is left alone with a note), column alignment by comma / semicolon / tab (auto-detection only recognises pipe, equals and colon — commas in prose would get reflowed — so each of those three has its own command in the palette), and a **document statistics card** (View menu or the Ctrl+E palette: lines, non-blank lines, characters, Han characters, words and blank-line-separated paragraphs, plus selection figures — a read-only card computed once when it opens, never per frame)
- **Editing safety**: read-only lock (all content-changing actions rejected at the master gate), dirty marker (tab ● prefix + title bar), auto-save (flushed after a debounce once you stop typing), backup before save (overwrite `.bak` / timestamped history directory), Save All (File menu or `F10`: every dirty named tab is written one at a time with a "tab k of N" progress line; untitled tabs are named in the summary, failures carry their reason), external-modification detection (reject write and offer a reload prompt), per-tab close confirmation, aggregate confirmation for batch close
- **Session restore**: closing a dirty window asks nothing — snapshots flush in write-ahead order, then it exits; a runtime heartbeat does incremental backups; on startup the last UI is silently restored (tabs / cursors / scroll / unnamed content); abnormal exits are detected with a one-time restore prompt
- **Windows & tabs**: multiple tabs (double-click blank to create, × close button, middle-click close, pin, context menu, restore last closed, `Ctrl+P` fuzzy quick-switch), command palette, menu bar consolidating common commands, fixed status-bar sections, globally remappable hotkeys, window position & size memory, fullscreen / always-on-top, automatic data isolation between copies, single-instance mutex and file forwarding, window title-bar icon, open files from the command line / double-click in Explorer / "Open with" ("打开方式")
- **Log scenarios**: file watching (tail follow), files whose first line is `.LOG` auto-append a timestamp when opened, Log syntax coloring, `F5` insert date/time
- **Navigation aids**: scrollbar mark strip (orange hit / amber bookmark ticks, click to jump), **bookmark list panel** (open it from the command palette — `Ctrl+E` → "Bookmark list": every bookmarked line of the current tab in one scrollable list, click a row to jump there, `×` on a row to drop just that bookmark (undo brings it back), or clear them all from the header; it has no default combo, so give it one on the Settings → Keyboard Shortcuts page if you use it daily), indent guides, right-edge ruler column, link detection (URL / `file:///` open externally, `path:line` open in-editor with line jump), drag-and-drop of the selection (hold Ctrl on release to copy, insertion-point indicator, single undo step)
- **Paste that keeps indentation** (off by default): with **Settings → Appearance → Align Indent on Paste** turned on, a multi-line paste shifts as a whole block onto the indentation of the line the caret sits on — relative structure preserved, line endings and blank lines untouched, and nothing truncated. A tab-indented block pasted into space-indented lines is left exactly as it is (there "by how much" has no definition), and column-block and multi-cursor pastes are never rewritten. Off means a paste is byte-for-byte the clipboard, which is the default because re-indenting log bodies would be a real hazard
- **Clipboard history**: everything you copy or cut in this session stacks up, newest first (copying the same text again just moves it to the top instead of adding a second row). Open it from the command palette (`Ctrl+E` → "Clipboard history"): type to filter, `↑↓` to browse, `Enter` or a click inserts that entry at the cursor through the normal paste path — so it is undoable and obeys the read-only lock; `Esc` closes. Up to 20 entries / 4 MB are held, the oldest are dropped when the budget runs out and **kept entries are never truncated**; nothing is written to disk. It has no default combo, so give it one on the Settings → Keyboard Shortcuts page if you use it daily
- **Multi-cursor**: `Alt+click` adds / removes extra cursors (a plain click collapses back to one; with no overlay or confirmation present, `Esc` does too, while an overlay or confirmation consumes `Esc` first and keeps the cursors); `Ctrl+M` adds the next match of the current word / selection as a full cursor with its own selection (cyclic search, occupied occurrences skipped); `Alt+double-click` / `Alt+triple-click` add the word / the whole line body under the cursor **with its selection** (tapping the same range again drops it, and the line variant deliberately stops before the line break), so a cursor placed with the mouse can own a range too and sync editing replaces each point's own range; **split the selection into lines** turns a multi-line selection into one cursor at the end of every line it touches (`Ctrl+E` → "Multi-cursor: split the selection into one cursor per line" — all 26 Ctrl+Shift letters are already taken, so it ships without a default combo; assign one under Settings → Keyboard Shortcuts); with multiple cursors, typing / backspace / delete apply at every point in sync — one undo step per action, and consecutive single-character typing across all points merges into a **single** undo step exactly like ordinary typing (paste, a keystroke that consumes a selection, and backspace / delete always start a new group), and undo / redo restore the full multi-cursor state (capped at 1000 cursors). A selection-carrying cursor collapses to a caret before it steps on `Left` / `Right`, exactly like a single cursor, so a range never widens by itself; the click counter is shared with ordinary clicks, which means a plain click landed right after an `Alt+click` counts as a double-click (it selects that word and collapses back to one cursor). Sync editing currently covers the **inline** part only: a backspace at line start, a delete at line end or `Enter` collapses back to a single cursor first and then runs the normal path
- **Change history in the gutter** (on by default): a 2px strip on the left edge of the line-number column marks the lines you changed or added since the last save, and a fainter tick marks unchanged lines inside the same changed block (where you reverted to). It is derived from the saved baseline by a line diff, never from a change journal, so it cannot drift: undo, cross-tab replace and reload all update it on the spot. Unsaved lines vanish the moment the save lands. Per page, purely display — it never touches content, the dirty flag or undo, and very large documents are not analyzed (the strip simply stays off; turn it off under Settings → Appearance)
- **Find in files**: enter via the "在文件中查找" button in the find bar or `F12` (query, case and regex toggles shared with document search); the folder defaults to the current file's directory and can be changed via a folder picker; background scanning is cancellable with a live scanned-file counter, encoding sniffing and binary rejection are inherited, hidden and common build directories are skipped (capped at 20k files / 5k matches with explicit truncation); clicking a hit selects it in an open tab or opens the file and locates the match; the panel can also take a replacement string and preview how many files/occurrences would change — counting only, nothing is written. Once that preview is shown, Replace All appears: it only touches the files the preview approved, writes a sibling `.bak` per file before saving atomically, skips files changed since the preview alongside open tabs and encodings that cannot be written back (e.g. UTF-16), and a failure only affects that file (listed in the summary); there is no cross-file undo, roll back from the `.bak`
- **Replace across all tabs**: the find bar's "Replace All In Tabs" button (also `Ctrl+E` → that command; it ships without a default combo — assign one under Settings → Keyboard Shortcuts) applies the current query to **every open tab**, unnamed drafts included. Literal / whole-word / regex share one implementation with plain Replace All, each page normalized to its own dominant line ending; read-only pages are skipped and named in the status line, pages with no hit are not touched at all (no dirty flag, no wasted undo step), and every changed page undoes on its own. Regex runs off the UI thread against the same per-run text budget a single document already gets, so pages that do not fit are reported as skipped rather than silently mangled
- **Column editor**: `F6` opens a dialog (also in the Edit menu) that inserts repeated text or incrementing numbers into a column block line-by-line — including the zero-width insertion column from an Alt+Shift vertical drag — with number base (dec/hex/bin/oct), negative steps, and zero-padding; each confirm is a single undo step with per-field validation
- **Per-tab display**: per-tab word wrap three-state (follow global / on / off, View menu), per-tab font-size override (Ctrl+scroll affects only the current tab, reset via View menu), both saved with the session snapshot; with soft wrap on, `Home` / `End` move by visual row and `Alt+Home` / `Alt+End` go to the logical line edges

## Keyboard Shortcuts

The following are the default combos, all remappable on the **Settings → Keyboard Shortcuts ("设置 → 快捷键")** page (click "Modify" ("修改") and press the new combo; Esc cancels; conflicts are rejected; "Restore All Defaults" ("全部恢复默认") resets everything in one click). `Enter` / `Tab` / `Insert` / `Esc` have fixed semantics and are not in the registry. `Esc` first dismisses overlays/confirmations (keeping the multi-cursor set or column-block selection intact), then collapses those transient selections when nothing else is open, and only closes the window when there is nothing left to dismiss. If you forget a key, press `Ctrl+E` to open the command palette and fuzzy-search any command to run directly.
Commands that used to be mouse-only on the menus are registered too — most carry no default combo (they steal no key) and the palette lists them like any other action (Markdown preview got `Ctrl+H` in round 315): Save As, recent files, open settings, word wrap, whitespace / line-ending marks, theme, backup-on-save, the per-tab wrap three-state and per-tab font-size reset, and the two find-hit commands (mark hits as bookmarks / copy hit lines), plus splitting a selection into one cursor per line. Assign them a key on the same page if you use one often.

<details>
<summary><strong>Files &amp; Tabs</strong></summary>

| Default combo | Action |
|------|------|
| Ctrl+O / Ctrl+S | Open / Save |
| Ctrl+T / Ctrl+W / Ctrl+Tab / Ctrl+Shift+Tab | New / Close / cycle forward / cycle backward through tabs |
| Ctrl+Shift+W | Restore the last closed tab (remembers the most recent 10 named tabs in-session) |
| Ctrl+P / Ctrl+E | Quick tab switch (fuzzy) / Command palette (fuzzy-search all commands) |
| Ctrl+Shift+G / Ctrl+Shift+Q | Copy full path / Copy file name (current tab) |
| Ctrl+Shift+V | Open containing folder (locate the current file in Explorer) |
| Ctrl+R | Toggle read-only lock (edits and undo are all rejected) |
| F8 | Toggle file watching for the current tab (tail follow) |
| F12 | Find in files: background scan of the current file's folder (changeable via a folder picker); clicking a hit opens/switches to it and locates the match |

</details>

<details>
<summary><strong>Editing</strong></summary>

| Default combo | Action |
|------|------|
| Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z | Undo / Redo (two default key sets coexist) |
| Ctrl+C / Ctrl+X / Ctrl+V / Ctrl+A | Copy / Cut / Paste / Select All (copies or cuts the whole line when there's no selection) |
| Ctrl+← / Ctrl+→ | Word navigation (Shift passes through = extend selection to the word boundary) |
| Ctrl+Backspace / Ctrl+Delete | Delete to start / end of word |
| Enter / Tab / Shift+Tab | Smart-indent newline / block indent (inserts a tab when there's no selection) / outdent |
| Insert | Toggle overwrite mode (typing replaces character-by-character; paste and IME commit always insert) |
| Ctrl+D / Ctrl+L | Duplicate current line below / Delete current line |
| Ctrl+Shift+↑ / Ctrl+Shift+↓ | Move current line up / down (a multi-line selection moves as a block) |
| Alt+Shift+drag | Column (rectangular) selection: typing/backspace replaces or deletes line-by-line, Ctrl+C/X copy or cut the block, Esc cancels; a vertical drag creates a zero-width insertion column (2px indicator) = insert before that column |
| Alt+click | Multi-cursor: add / remove an extra cursor at the clicked spot (plain click collapses to a single cursor; Esc does so only when no overlay or confirmation is present) |
| Double-click | Select the word under the click (word and whitespace runs taken whole, punctuation single char; CJK runs count as one word; at line end it takes left). Keep holding and drag = extend by whole words |
| Triple-click | Select the whole line (including its line break, same shape as "cut line"); keep holding and drag = extend by whole lines |
| Shift+click | Extend the selection to the click; the anchor stays put (Shift+click inside a selection does not start a drag) |
| Right-click in the text | In-place context menu: undo/redo, cut/copy/paste, select all, delete line, duplicate line, toggle comment, toggle bookmark, find/replace, go to line, go back / forward to the previous position, find in files, bookmark the hit lines, copy all hit lines, copy file path (content-changing items are greyed out on read-only pages, and the two hit-link items until there are hits) |
| Ctrl+M | Multi-cursor: add next match (next occurrence of the current word / selection, cyclic search; unavailable with soft-wrap / column block / IME composing) |
| F6 | Column editor dialog: insert repeated text or incrementing numbers into the block line-by-line (base / step / zero-padding adjustable) |
| F5 | Insert current date/time at the cursor (`YYYY-MM-DD HH:MM`, local timezone) |
| Ctrl+Q | Toggle line comment (`//` `#` `--` `::` prefix auto-selected by syntax) |

</details>

<details>
<summary><strong>Line Operations &amp; Text Conversion</strong></summary>

With a selection only the touched lines are processed; without one the operation applies to the whole document. Each operation is a single undo snapshot, and bookmarks move along by the line mapping.

| Default combo | Action |
|------|------|
| Ctrl+Shift+S / Ctrl+Shift+D | Sort lines ascending / descending (code-point order, case-sensitive) |
| Ctrl+1 / Ctrl+2 | Sort by number ascending / descending (the first signed integer in the line is the key; lines with no number always sort last) |
| Ctrl+3 / Ctrl+4 | Sort by line length ascending / descending (character count is the key) |
| Ctrl+Shift+E | Reverse line order (palindromic blocks are a no-op) |
| Ctrl+Shift+K / Ctrl+Shift+Y | Remove duplicate lines (keep first occurrence) / remove consecutive duplicate lines (keep the first of each run) |
| Ctrl+Shift+N / Ctrl+Shift+R | Delete empty lines / delete blank lines (including lines containing only whitespace) |
| Ctrl+Shift+J / Ctrl+Shift+H | Merge lines / Split lines |
| Ctrl+Shift+U / Ctrl+U / Ctrl+5 | Uppercase / Lowercase / Capitalize each word |
| Ctrl+Shift+T / L / B | Trim trailing / leading / both leading & trailing whitespace (full-width spaces and NBSP count too) |
| Ctrl+Shift+I / O / P | Leading tabs to spaces / all tabs to spaces / leading spaces to tabs |
| Ctrl+6 / Ctrl+7 | Selection Base64 encode / decode |
| Ctrl+8 / Ctrl+9 | Selection URL percent-encode / decode |
| Ctrl+0 / F7 | Selection MD5 / SHA-256 digest (replaces the selection with the result) |

</details>

<details>
<summary><strong>Find, Bookmarks &amp; Navigation</strong></summary>

| Default combo | Action |
|------|------|
| Ctrl+F / F3 / Shift+F3 | Find/replace bar (auto-fills the selection if any) / Find next / Find previous |
| Ctrl+Shift+A | "Find All" ("查找全部") results panel (line:col + line excerpt, click to jump; huge result sets show only the first 500) |
| Ctrl+G | Go to line (accepts `line:column`; column optional, full-width colon works, out-of-range clamps to the line end) |
| Alt+Left / Alt+Right | Go back / forward to the previous editing position (clicks, go-to-line, bookmark jumps and find-hit jumps are recorded; typing and arrow keys are not. Fixed semantics — not in the hotkey registry, not remappable; AltGr i.e. Ctrl+Alt is not hijacked) |
| Ctrl+Home / Ctrl+End | Go to start / end of document |
| Home / End | Smart line start (toggles between the first non-blank and the real column 0; equals line start when there is no indent) / line end (with soft wrap on: start / end of the current **visual** row) |
| Alt+Home / Alt+End | Start / end of the **logical** line (crosses wrapped segments; fixed semantics, not remappable) |
| Ctrl+Shift+M | Jump to the other side of a matching bracket (works when the cursor is adjacent to `()` `[]` `{}`; both sides show an underline simultaneously) |
| Ctrl+F2 / F2 / Shift+F2 | Toggle bookmark on current line / Next / Previous (wraps around at the edges; amber dot on the left of the line-number gutter) |
| Ctrl+Shift+F2 / Ctrl+Shift+C / Ctrl+Shift+X | Clear all bookmarks / Copy all marked lines / Delete all marked lines |
| Ctrl+B / Ctrl+I / Ctrl+\` / Ctrl+J | Markdown pages: wrap the selection in bold / italic / inline code / strikethrough, **press again to unwrap it** (with no selection an empty pair lands with the caret between the markers; italic uses `*` rather than `_` because `_` inside a word opens nothing on GitHub) |
| Ctrl+K | Markdown page: turn the selection into `[label](target)` — the caret lands inside the parentheses, ready for the URL |

</details>

<details>
<summary><strong>View &amp; Window</strong></summary>

| Default combo | Action |
|------|------|
| Ctrl+scroll / Shift+scroll | Zoom **current tab** font size (10–48px, per-tab override; the global default lives in Settings → Font) / horizontal scroll |
| Ctrl+= / Ctrl+- / Ctrl+Shift+0 | Grow / shrink / reset the **global default** font size — keyboard twins of the View menu's three zoom items (`Ctrl+Plus` and `Ctrl+Shift+Plus` also grow; `Ctrl+scroll` above still overrides the current tab only) |
| F11 / F9 | Toggle fullscreen / always-on-top |
| Ctrl+Shift+F | Format JSON (JSON files only; errors point to line:col) |
| Ctrl+H | Show / hide the Markdown preview pane (the same message as the View menu and the palette; other syntaxes just get a status message) |

The View menu also offers a per-tab word-wrap three-state switch (follow global / on / off)
and "reset tab font size"; both overrides are saved with the session snapshot.

</details>

## Interface

**Menu bar ("菜单栏")**: The top "File / Edit / View / Settings" hosts the common command entries (File: open / save / save as / recent files / restore last closed; Edit: clipboard and edit suite / find & go / timestamp / line comment; View: zoom / theme / invisible-character marks / Markdown preview / recent files panel; Settings: popup entry and backup mode). The expanded overlay keeps a stable position; clicking another menu-bar item slides straight across to it, and clicking blank space or pressing Esc collapses it. Actions that didn't make it onto the menus (read-only, watch, text tools, etc.) go through the command palette or hotkeys.

**Command palette (Ctrl+E) / quick switch (Ctrl+P)**: The data source is the full hotkey registry plus the current session's tabs, so a newly registered action automatically shows up in the palette; fuzzy matching is case-insensitive (contiguous hits and word starts are weighted); commands can be looked up by id fragment (e.g. `readonly`) and tabs by path fragment; ↑↓ selects, Enter runs, Esc closes. `F4` binds a key to the highlighted command right there — the same capture flow the Settings page uses, with its conflict checks — and the key column shows the combo **in effect** (your remapping, not the factory default); an action with no key at all shows `—`, and the card's bottom row spells out these gestures.

**Tab context menu ("标签页右键菜单")**: 📌 Pin/Unpin (pinned tabs are exempt from single and batch close), Save, Save As / Rename, Copy Full Path, Copy File Name, Close, Close Other Tabs, Close Tabs to the Right; a batch close with unsaved changes pops one aggregate confirmation. Double-click the blank area of the tab strip to create a new tab, and middle-click closes a tab.

**Status bar ("状态栏", fixed sections)**: The far left is the file path (truncated to a fixed width); the vertical bar is followed by the persistent statistics group "Length · Lines · Line · Column · Position" ("长度 · 行数 · 行 · 列 · 位置"; Position = the cursor's character offset in the whole document, 1-based), then elastic blank space in the middle; the right vertical bar separates the fixed "Selection · Line endings · Encoding" ("选区 · 行尾 · 编码") — the two bar positions stay constant, so a selection appearing or disappearing only updates the numbers. The line-ending / encoding labels are clickable and pop a menu.

## Find & Replace

Default is literal matching; the find bar's ".* Regex" (".* 正则") toggle switches regex mode — capture groups are supported and replacement can reference `$1` (`^$` per-line anchoring requires `(?m)` on first); the "Match Case" ("区分大小写") and "Whole Word" ("整词") toggles narrow the hits as needed (whole word is not applied in regex mode, where boundary semantics are expressed by the pattern itself). The scan runs in the background debounced (200ms); all in-viewport matches get an amber background and the find bar shows a live hit count ("Scanning…" ("扫描中…") while scanning). `Ctrl+F` with a selection auto-fills its text as the query (up to 10,000 characters). An invalid regex reports an error in the status bar; regex replacement in very large documents has a character cap, beyond which it prompts you to switch to literal mode.

## Soft Wrap & Display

**Soft wrapping (word wrap)**: Settings → Appearance ("设置 → 外观"), the "Word Wrap" ("自动换行") toggle (default off; the "View" menu keeps it in sync). Lines break at real glyph pixel width with word boundaries preferred (spaces, hyphens, and CJK boundaries offer break opportunities; forbidden line-start characters are avoided), so non-monospace / CJK fonts stay accurate; the cursor, selection, bookmarks, bracket hints, line numbers, and line-end markers are all positioned by visual line; vertical motion keeps the target column; while on, the horizontal scrollbar is hidden and column editing is refused; the line end and right edge always reserve one CJK character width.

**Invisible-character marks (Settings → Appearance)**: "Show Whitespace" ("显示空白字符") draws a faint dot at space positions and a short dash for tabs; "Show Line-End Symbols" ("显示行尾符") draws a short vertical mark at each line's end. Purely a render-layer overlay; document content and cursor behavior are unchanged.

**Configurable indentation (M2: settings I1, editing semantics I2, and rendering geometry I3 are wired; real-device acceptance is pending)**: Settings → Appearance offers Tab Width (Auto, resolving to 4 columns, or an explicit 1–16) and Tab Behavior (Auto / Tabs / Spaces). Changes are written to `config.toml` (`tab_width`, `tab_behavior`) immediately; missing legacy fields mean Auto and out-of-range values are normalized. Two unbound, assignable cycling commands live in the command palette: Tab Width (Auto / 2 / 4 / 8) and Tab Behavior (Auto / Tabs / Spaces). The effective width and behavior are resolved into every page (new, restored, and already-open tabs; changing them does not dirty a document or touch undo). **Editing semantics (I2)**: manual Tab, Shift+Tab, selection and column-block indent/outdent, the three Tab↔Spaces conversion commands, smart-indent Enter and its fallback, and multi-cursor whitespace edits all consume that same per-page value; Auto/Tabs write one literal tab for newly inserted indentation, explicit Spaces writes the effective number of spaces, outdent removes one tab or at most the effective width in spaces, and Auto smart indent still prefers the document’s own step and uses the effective width only when the document offers no evidence. **Rendering geometry and navigation (I3)**: visible tab width, row layout and tab expansion, cursor and click hit testing, vertical goal columns, horizontal-scroll content width, soft-wrap break points and visual rows, selection bands, line-end/whitespace marks, and indent guides all read the same per-page width; after a width change open pages reflow on the next frame and stale row-layout/wrap caches are discarded. The renderer no longer inherits the text shaper’s implicit 8-column tab default (measured to disagree with the 4-column model before I3); tabs now render at the effective width, 4 columns by default. Only global settings are implemented (no per-page overrides); real-device acceptance is still pending, so headless passes are not real-device passes.

**Body font selection**: In the settings popup you can filter the installed system fonts by keyword and pick the glyph family for body and UI; "Restore Default" ("回退默认") restores the built-in monospace font. If the selected font isn't installed, this launch auto-falls-back and warns once in the status bar, without discarding the config. A monospace font that includes CJK glyphs is recommended (e.g. 更纱黑体 (Sarasa Gothic), Noto Sans Mono CJK SC, 新宋体 (NSimSun)); a non-monospace font makes column alignment look uneven, but the cursor, clicks, and selection still snap to real glyph positions.

**Interface language (Settings → Appearance, dropdown)**: Simplified Chinese or English. Switching it re-labels **every** user-visible string immediately — the menu bar and every drop-down menu, the settings dialog (page names, row titles, row descriptions, value labels), the find overlay, the command palette, the tab context menu, the status-bar section labels, the confirmation and banner buttons, the shortcut descriptions, and all status and error messages. The interface font family follows the language too (Chinese → Microsoft YaHei family, English → Segoe UI family), while **the editor text and Markdown preview are unaffected**. The choice is written to `config.toml` immediately (`language = "zh-CN"` / `"en"`); hand-edited or unknown values fall back to Simplified Chinese on load without blocking startup. Settings search filters in the current language. Adding another language means one more column in the core string table — and a missing translation fails the build.

## File Watching & Read-only

**File watching (F8)**: When on, it patrols the current tab's (mtime, size) every 2 seconds — a clean tab changed externally is silently reloaded; a dirty tab is never silently reloaded (it's still left to the prompt bar for you to decide). **Tail follow**: if the view was at the bottom before a reload, after it the cursor lands at the end and scrolls to the bottom; otherwise the pre-reload view is restored. Great for watching logs. Watch state is session-only and isn't saved into the snapshot.
An untitled tab has no on-disk file to watch yet: F8 refuses to enable watching and tells you to save first; named tabs toggle as usual.

**`.LOG` auto-timestamp**: A file whose first line is exactly `.LOG` gets the current date/time appended to the end when opened normally (the classic `.LOG` convention); the session-restore path doesn't append, and after appending the file is truthfully marked dirty.

**Read-only lock (Ctrl+R)**: Every content-changing action (including undo/redo) is rejected at the master gate; unrecognized new actions fail-safe to a default deny. Navigation, bookmarks, copy, and other read-only actions still work; a rejected action only warns and never marks dirty.

**Persistent mode badges**: After the position readout, the status bar keeps showing the active modes of the current tab — `● OVR` (overwrite), `● RO` (read-only), and `● WATCH` (file watching) — in the current interface language. They do not disappear on the next edit or when another transient status message arrives; switching tabs updates them from the newly active page, and `● OVR` disappears when loading another document resets overwrite mode. Even with all three badges visible, the line-ending, encoding and syntax controls stay inside and clickable at the minimum window width.

## Session Snapshots & Startup Restore

Closing the window with unsaved changes **usually no longer asks for confirmation** (except while a recovery prompt is pending — see below): all dirty tabs (including unnamed ones) are automatically written to the snapshot area (`%APPDATA%\editpad\instances\<instance key>\snapshot\`) and then it exits directly — asking "save or not?" is deferred to the next launch. Writes use a write-ahead order of page files first and the manifest second, so a power cut or crash at any moment never leaves a half-written session; when snapshots total more than 64MB the oldest are evicted first. When no recovery prompt is pending, the confirmation bar's "Discard Changes" ("放弃更改") means discarding this session's snapshots too.

**Reopening = the last interface**: On startup it silently rebuilds all tabs from the session manifest — unsaved content returns as-is from the snapshot (staying dirty), clean files automatically reload, and the tab order, active tab, and each tab's cursor and scroll position are all restored; unnamed-tab numbering continues. If the last run was an abnormal exit (the manifest lacks a proper shutdown marker), it pops a one-time "Detected an unsaved workspace" ("检测到未保存的工作区") prompt for you to choose restore or discard. Restore volume is bounded by a memory guardrail (256MB); when exceeded it keeps the active tab and summarizes in the status bar. If you exit while the recovery prompt is still undecided, it does not overwrite the crashed session with the current tabs: unsaved current tabs still go through the save/discard confirmation, the crashed session stays on disk, and the prompt appears again next launch — click "Discard" on the prompt first if you want to throw it away. If files were passed on the command line (double-click / "Open with"), session restore is skipped this launch and each file is opened directly; the snapshot is left untouched, so the next parameterless launch can still restore. Windows opened by an explicit launch flag (`--read-only` / `--new-instance` / `--single-file`) take no part in sessions at all: they neither restore nor write — at the cost that their own unnamed tabs will not come back after a crash.

**Runtime heartbeat fallback**: While editing, every `snapshot_interval_secs` seconds (default 10, allowed 5–120) it patrols dirty tabs and incrementally writes only tabs whose content changed into the snapshot area — crash or kill mid-typing, and after restart you lose at most one interval of input. Documents over 16MB don't take part in heartbeat rewrites (written only on exit). The intermediate manifest the heartbeat writes lacks the "normal shutdown" marker, which is precisely the criterion the abnormal-exit detection uses.

Privacy switches (configured in `config.toml` in the instance directory):

- `enable_snapshots = false` — turn it off entirely (clears the existing snapshot area on startup);
- `remember_session = false` — don't restore the UI and don't write a manifest on exit (clears existing sessions on startup);
- `exit_mode = "ask"` — restore the old "ask every time" confirmation-bar behavior.

These switches, together with theme / font size / auto-write-after-edit (default off: edits stay in the window and only `Ctrl+S` writes the original file; when on, an externally changed file refuses the write first and prompts; the delay seconds are adjustable), are all collected into the "Settings" ("设置") popup, and changes are written back to `config.toml` immediately — no manual editing of the file needed; the popup's tail includes a read-only hotkey quick-reference table.

## Save, Backup & Encoding

**Backup on save (Settings → Save)**: Before overwriting an existing file, a copy of the on-disk old version is made — "Overwrite `name.bak`" ("覆盖式 name.bak") writes a single backup in the same directory each time; "Timestamped history" ("时间戳历史") writes into the `name.bak.d/` directory, archived per second. Files over 64MB are automatically skipped; a failed backup only warns in the status bar and never blocks the save itself.

**Encoding & line endings (clickable in the status bar)**: The encoding menu lets you choose "Save as UTF-8 / UTF-8(BOM) / GBK / Big5 / Shift_JIS / EUC-JP / EUC-KR" — after choosing, the tab remembers that preference (used on every subsequent save, reset on reload or save-as to a new path); characters that a legacy encoding can't represent (such as emoji) are written as `&#number;` numeric entities with an explicit notice. Where transcoding is irreversible (e.g. GBK→UTF-8, removing the BOM) the status bar explains it. The line-ending menu shows the current dominant line ending and can convert to CRLF (Windows) or LF (Unix) in one click, normalizing mixed endings; conversion is an ordinary document edit — undoable, and it participates in auto-save and snapshots. An unnamed tab needs a "Save As" first to get a path before it can choose a save encoding.

**Manual reload from disk**: The File menu and command palette offer "Reload" (disabled on untitled tabs). It has no default shortcut; press F4 on its palette row or bind one in Settings → Hotkeys, so a named tab can still be re-read after dismissing the external-change bar with Esc. A clean tab reloads immediately. A dirty tab first asks for confirmation: only "Discard and Reload" drops the unsaved buffer, while Cancel or Esc preserves the text, undo history and any pending autosave. A successful reload resets old undo/redo, bookmarks, column blocks, multi-cursors and the dirty baseline through the shared load pipeline while keeping the read-only lock; only that tab is removed from the external-change queue. Busy and untitled tabs never start a load.

**Recent-files cursor memory**: When you reopen a file from "Recent Files", the cursor and vertical scroll return automatically to where they were when that tab closed (each memory travels with its file; with "Remember Recent Files" ("记住最近文件") off the cursor records are cleared too, leaving no privacy trace). Before displaying, the list pre-checks whether the files still exist.

## Multiple Copies & Single Instance

Config and session snapshots live in `%APPDATA%\editpad\instances\<instance key>\` — the instance key is derived automatically from **the exe's location** (FNV-1a 64-bit hash), so **each copy keeps its own data**: settings, recent files, and unsaved sessions are mutually invisible (updating / reinstalling to the same location keeps the data). On first run, a legacy-layout `%APPDATA%\editpad\` is moved wholesale into the first instance directory.

The same copy runs **only one instance at a time** (the mutex name derives from the instance key; copies at different locations coexist): a second launch with a file argument writes the path into a handshake file and forwards it to the running instance, opening it in a new tab; without an argument it pops a one-time native prompt and exits.

**Launch flags**: each of the three explicit flags opens its own **separate window** — it does not join the running instance, takes no instance mutex, receives no forwarded files, and neither reads nor writes session snapshots or settings:

| Flag | Effect |
|---|---|
| `--read-only` | Window-level default read-only: opened files are locked page by page; `Ctrl+R` still unlocks and Save As is unaffected; `Ctrl+S` on a locked page is refused and autosave never writes it |
| `--new-instance` | Open another full multi-tab window even if one is already running |
| `--single-file` | Single-file window: no tab bar; opening another file replaces the current page (refused while unsaved); closing the last page closes the window |

File-manager View/Edit presets: View `Editpad.exe --read-only --single-file "%1"`, Edit `Editpad.exe "%1"` (joins the running window). Every View opens a new window — viewer-window reuse is out of scope for this version.

**Window memory**: The window position and size are recorded to `config.toml` just before closing, and the next launch restores them (drag/resize is throttled and flushed live, with a fallback write on close; geometry isn't remembered while fullscreen).

## Format Support

- Common code languages are colored automatically by extension (75 syntaxes / 219 extensions bundled with syntect, plus a maintained alias table). The alias table fills in what the bundled index cannot find — or gets *wrong*: `log` / `md` / `markdown` / `toml` / `ini` / `cfg` / `conf` / `mk` / `yml` / `dockerfile` / `ps1` / `psm1` / `psd1` (the last four point at the embedded mini-syntaxes below), plus `ts` / `mts` / `cts` / `mjs` / `cjs` (borrowing JavaScript), `scss` / `less` (borrowing CSS) and `jsonc` / `json5` (borrowing JSON) — a family is only borrowed when measurement shows it cannot miscolor the *next* line: `tsx` / `jsx` are therefore not borrowed, because the JS grammar reads the `/` of `</div>` as the start of a regex literal and that state survives across lines (measured: the `}` on the following line came out entirely in the string color); `.h` is pinned to **C++** (the bundled index scans backwards and handed `.h` to Objective-C);
- Embedded mini-syntaxes: **Log** (ERROR/WARN/INFO/DEBUG levels colored + timestamps), **TOML** (section names / keys / strings / comments), **Dockerfile** (instructions / strings / variables / comments / ports) and **PowerShell** (cmdlets / strings / variables and parameters / keywords / comments / numbers), shipped with the single binary;
- Extensionless files are sniffed by content: shebang, `<?xml`, JSON/YAML heuristics, conventional file names (`Dockerfile` / `Makefile` / `.env` / `.gitconfig` / `.bashrc` — a leading-dot name has no `Path::extension()`, so it can only be matched whole), and finally the bundled `first_line_match` regexes (`<?php`, `<!DOCTYPE html>`, `-*- Mode: C -*-`, `%YAML`, `This is pdfTeX, Version ` …);
- The right end of the status bar shows the **syntax of the current tab** (click it to open the "change syntax" panel and search across all 79 languages): when an extension is misdetected, when the content says nothing, or when a language is simply not in the alias table, the user now has somewhere to override it. The choice touches only that tab, writes no characters, never marks the tab dirty and works on read-only pages; **on a page that has a path the choice is remembered in settings** — keyed by extension, or by whole file name when there is no extension to read (`.env`, `dockerfile`) — so files of that class come up corrected next time, and the first row of the panel ("auto-detect") is the escape hatch that clears the record; an untitled page has nowhere to record it, so it applies to that page only;
- The line-comment prefix used by `Ctrl+Q` is looked up by the real syntect syntax name: `#` (bash / Makefile / TOML / Dockerfile / YAML / Perl / R / Tcl …), `--` (SQL / Lua / Haskell / AppleScript), `;` (Lisp / Clojure), `%` (Erlang / MATLAB / LaTeX / BibTeX), `'` (ASP) and `::` (batch); languages that only have block comments, or are not code at all (Markdown / JSON / CSS / HTML / XML / Log), are left untouched;
- Markdown files offer a "Markdown preview" ("MD 预览") panel (headings / paragraphs / ordered and unordered lists with numbers, nesting and task boxes / quotes / fenced code colored by the fence language / tables / horizontal rules, plus inline bold, italic, strikethrough, code spans and links & images; text wraps to the panel width, links are clickable, colors follow the theme; the preview sits side by side with the editable text and its widget tree is cached across frames with throttled swaps, rendered read-only); on the **writing** side Enter continues lists and quotes (`> - item` → `> - `, an empty item steps out one level, an empty bar steps out of the quote, ordered numbers carry over, task boxes come out empty), and `Ctrl+B` / `Ctrl+I` / `Ctrl+\`` / `Ctrl+J` / `Ctrl+K` wrap the selection in bold / italic / inline code / strikethrough / a link — **press again to unwrap**; Ctrl+Q does not apply on Markdown (it has no line-comment prefix) so it never sprinkles `//` into the prose. Enter inside a fenced code block no longer continues lists or quotes. The command palette also has Markdown block formats (headings 1–6, bullet / ordered / task lists, quote, toggle task checkboxes, wrap the selection in a code fence or unwrap it) with no default keys; click task boxes in the preview to toggle the exact source character (stale clicks are rejected and force a refresh), fenced blocks carry a language header and copy button, and table columns are weighted by content width. With the preview open on a wide window, a top-level heading outline appears beside it; clicking an outline entry or an in-page `#heading` link scrolls only the preview (percent-encoded fragments and duplicate-heading suffixes are supported). The command palette's "Markdown: jump to heading…" (no default key; assign one if you like) opens the preview if needed and lists the current headings — type to filter, then press Enter to jump; this also works in narrow windows and from the keyboard alone. Scrolling the preview with the wheel or scrollbar highlights the current section in the outline (the last heading is selected at the bottom when it cannot reach the top). The command palette's "Markdown: choose a language for the fenced code block…" (no default key; assign one if you like) lists common fence languages that the built-in highlighter recognizes, plus plain text; picking one wraps the selection in a language-tagged fence, or rewrites only the opening fence's info string when the caret is already inside a fence (plain text removes the tag without unwrapping, and an unclosed fence is never guessed at);
- JSON files support `Ctrl+Shift+F` to validate and format in one click;
- Switching between light and dark themes rebuilds the highlight colors wholesale, so no light-theme residual colors remain in dark mode.

## Technical Approach

Three pieces keep large files as smooth as small ones:

| Stage | Approach | Corresponding crate |
|------|------|-----------|
| Storage | Rope tree structure, O(log n) edits | `ropey` |
| Loading | Background-thread streaming read + encoding detection (UTF-8 / GBK / UTF-16) | `encoding_rs` |
| Rendering | Viewport virtualization — layout & highlight only for the visible few dozen lines | Custom-drawn component |
| Coloring | Checkpoint-style per-line lazy highlighting, supporting random viewport access | `syntect` |

Architecturally, **core and shell are separated**: `crates/core` is the pure logic layer with zero GUI dependencies (document model, encoding loading, atomic save, search, highlighting, snapshots, text tools, etc.), and `crates/app` is the iced (0.14, tiny-skia software rendering) UI shell. If a terminal version is ever wanted, core is reused as-is. `vendor/iced_tiny_skia` is the in-place-maintained render-layer patch (selection residue lines and layer-stack growth caused by partial-invalid rendering are fixed here).

## Directory Structure

<details>
<summary><strong>Project layout</strong></summary>

```
editpad/
├── Cargo.toml                  # workspace: core + app
├── rust-toolchain.toml         # toolchain locked; rustfmt.toml is the format config
├── crates/
│   ├── core/                   # pure logic layer (zero GUI deps, testable/reusable standalone)
│   │   ├── src/                # document / search / find_in_files / highlight / loader / saver /
│   │   │                       # settings / snapshot / json / markdown / brackets /
│   │   │                       # toolkit / paths / syntaxes / error
│   │   ├── tests/              # edge-case input batch + random-edit differential fuzz
│   │   └── examples/           # load / find / replace / highlight / memory benchmarks
│   └── app/                    # iced UI shell
│       ├── src/
│       │   ├── main.rs         # iced entry + Message enum + module registration
│       │   ├── update/         # update() dispatch, split by domain (file / tabs / find / edit / settings)
│       │   ├── view/           # view assembly, split by concern (overlays / find_panel / tab_menu / restore / …)
│       │   ├── settings_ui.rs  # settings popup UI + neutral styling
│       │   ├── state.rs        # Editpad state struct + Default
│       │   ├── hotkeys.rs      # hotkey registry (same data source as the command palette)
│       │   ├── load / find_scan / highlight_pave / press_observer / md_preview /
│       │   │   fonts / session / tab / autosave / heartbeat / chrome /
│       │   │   single_instance / icon.rs
│       │   ├── editor/         # custom virtualized editor
│       │   │   ├── core.rs     # EditorCore struct + geometry/layout accessors
│       │   │   ├── edit / motion / undo / block / cursors / dnd / links /
│       │   │   │   highlight / wrap / metrics / scrollbars.rs   # impl split by domain
│       │   │   ├── view/       # painting layer (mod + paint / colors / font)
│       │   │   └── *_tests.rs  # tests accompanying the impl files (#[path]-mounted submodules)
│       │   └── tests/          # app-layer tests split by domain (tabs/file/find/session/…)
│       └── assets/             # assets such as app.ico (embedded into the exe by build.rs)
├── vendor/iced_tiny_skia/      # in-place-maintained render-layer patch
├── tools/                      # in-repo helper scripts (gen-bench-log.ps1 builds the sample)
├── dev-assets/                 # large-file acceptance sample (script-generated, gitignored)
└── package.ps1                 # release packaging (build → stage → zip → SHA256)
```

</details>

## Testing & Quality

- Every core-layer pure-logic function is covered by unit tests;
- Random edit sequences (interleaved insert / delete / replace-all / undo-redo, mixing three kinds of line endings, CJK, and emoji) are differentially compared step-by-step against a `String` reference implementation (`core/tests/edit_sequence_fuzz.rs`, reproducible with a fixed seed);
- The editor layer separately checks structural invariants under random mixed operations and differentially verifies "undo all the way back to the initial, redo all the way up to a consistent final state";
- Rendering regressions use headless pixel-level assertions (composition, wrapping, selection band, scrollbar stability, etc.);
- Large-file performance and memory use the script-generated log sample as regression benchmarks (`core/examples/*_bench.rs`);
- Zero clippy warnings is the discipline line (`workspace.lints`).

## Development History

Milestones M0–M5 (skeleton → everyday usability → large files → highlighting →
multi-tab + encoding → session snapshots) are all done; everything after them
came out of a candidate pool and from user requests. This file deliberately does
not keep a running list: `git log` and the [releases](https://github.com/imluyg/editpad/releases)
are the record, and the authoritative Chinese document (`README.md`) carries the
milestone table under its 开发历程 section.

## License

Licensed under `Apache-2.0` (see `LICENSE-APACHE`), consistent with Rust ecosystem convention.
