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

> **Documentation policy**: [`README.md`](README.md) (Chinese) is the authoritative documentation; this English page is a release-time summary. The complete manual is [docs/manual.md](docs/manual.md) (Simplified Chinese).

## Highlights

- **Large files** — rope storage, background streaming load, and viewport-virtualized rendering keep the window responsive during a load and avoid parsing a huge log all at once.
- **Chinese-friendly** — inline system IME composition, with CJK double-width columns layered on real glyph layout so the caret, clicks, and selections stay aligned.
- **Built to preserve work** — closing a dirty window does not interrupt by default: snapshots are written ahead and a heartbeat backs up unsaved pages. The exact limits are below.
- **Discoverable and rebindable** — `Ctrl+E` fuzzy-searches every command; `F4` on a palette row assigns its shortcut. Menus, the status bar, and Settings share the same command set.
- **Portable distribution** — a single exe. Config and snapshots are isolated per program location under `%APPDATA%`, so multiple copies do not interfere.

## Quick Start

For normal use, download the Windows archive from [Releases](https://github.com/imluyg/editpad/releases), extract it, and run `editpad.exe`.

Building from source needs Windows 10/11, a Rust toolchain, and the Windows 10 SDK (`crates/app/build.rs` calls the SDK `rc.exe` to compile the icon and version resource).

```powershell
cargo run --release          # run
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
./package.ps1                # release packaging: build → stage → zip → SHA256
```

The large-file acceptance fixture is not stored in the repository; generate it with `powershell -ExecutionPolicy Bypass -File .\tools\gen-bench-log.ps1`. See the manual for details.

## Five-minute tour

- **Open and save**: drop a file in or press `Ctrl+O`; `Ctrl+S` writes back to the source file and `Ctrl+Shift+S` saves a copy. Autosave after edits is off by default and can be enabled in Settings.
- **Find, replace, and go to**: `Ctrl+F`, `Ctrl+H`, and `F12` cover in-page find/replace and Find in Files. Literal, whole-word, and regex modes are available; Go to Line accepts `line:column`. Find in Files honors common `.gitignore` rules and accepts include/exclude globs.
- **Command palette**: press `Ctrl+E` to search every command. Select a row and press `F4` to assign a shortcut immediately, without a detour through Settings.
- **Everyday editing**: multi-tab, column blocks, multiple cursors with cross-line synchronized editing, soft-wrap-aware visual-line navigation and full keyboard navigation, line operations, text conversions, JSON validation, Markdown preview, and document statistics are available from menus or the palette.
- **Get work back**: tab context menus can pin or reopen recently closed pages; after an abnormal exit, startup offers to restore the unsaved workspace.
- **Pre-save version history**: before an explicit save overwrites an existing file, the old raw bytes stay in the local instance data folder. Use “File History…” to restore (in memory only, undoable) or save a read-only copy. Autosave and isolated windows do not record versions.
- **Make it yours**: choose Light, Dark, or Follow System; Windows High Contrast uses the system palette, and turning off Windows animations keeps the caret and scrollbars steady. Font, indentation, autosave, backups, snapshots, and all shortcuts live in Settings, and the interface can switch between Chinese and English. Press `F1` for the bundled user manual.

## Snapshots and safety boundaries

By default, closing the window does not ask about each dirty page. Unsaved content is written to a local snapshot area, then the app exits; the next launch restores that session. **A snapshot is not a save**: it does not update the source file, so press `Ctrl+S` when the file itself must contain the changes. Settings → Session & Privacy can switch to asking every time, or disable snapshots and restore separately.

While editing, dirty pages are checked every 10 seconds and written to snapshots. Pages up to 16 MB are rewritten whole. Pages from 16 MB to 256 MB first receive a low-frequency whole-page base (on the next tick after about 30 seconds without edits, or after 3 minutes of continuous editing, at most one large page per tick); after that, each heartbeat with text changes appends only a delta segment instead of waiting 30 seconds or 3 minutes. Oversized changes, too many accumulated segment bytes or segments, a much smaller document, or a retry after a write failure fall back to a whole-page write. Restore replays the base plus segments; a missing or corrupt segment keeps the valid prefix and shows a degraded-restore notice in the status bar. Unsaved pages that exceed the memory guard (256 MB by default) on restore are no longer dropped: they remain as pending tabs that use no memory and are excluded from saving and autosaving. Free space and open one to load it, confirm explicitly for a single oversized page, and confirm again to discard it; the heartbeat and normal exit keep its snapshot protected. Pages over 256 MB are still written only on a normal exit. See [Decision 0002](docs/decisions/0002-snapshots-and-close.md) and the manual for the boundaries and fallback conditions. Version 0.2.0 only reads the base from a new manifest, so do not open an unresolved recovery session with 0.2.0 after upgrading. Snapshots are plaintext files in the local instance data directory; enable or disable them according to your privacy needs.

Opening files through arguments (for example, a file association) prioritizes those files and does not replace the old session automatically. If the old snapshot still has unsaved content, a “Restore Alongside” entry appears at the top and the old snapshot is protected from the heartbeat until you decide.

**File history is neither a snapshot nor a save**: it is enabled by default and records old raw bytes only before an explicit save (Save, Save All, Save As over an existing file, and Find in Files replace-all) overwrites an existing file, under `history\` in the instance data directory. Limits are 20 versions per file, 256 MiB total, and 64 MiB per file, evicting the oldest first. Autosave, new files, isolated windows, and external edits are not tracked. Turning the switch off stops new captures; existing history is deleted only by the separately confirmed “Clear All History”. Restore replaces the current tab in memory as one undoable edit and never writes disk immediately. Read-only copies are temporary tabs excluded from session snapshots and autosave, and can be kept with Save As.

Diagnostic logs live under `logs\` in the same instance data directory and record only the version, platform, and fixed events—not document text, clipboard contents, or secrets. Settings → About can copy diagnostics or open the log folder; nothing is uploaded.

## Documentation

- **[Feature manual](docs/manual.md)** — complete features, shortcuts, file handling, and limits (Simplified Chinese).
- **[Changelog](CHANGELOG.md)** — user-visible changes per release.
- **[Architecture](docs/architecture.md)** — core/app split, editing and rendering model, async work, and persistence.
- **[Decisions](docs/decisions/README.md)** — long-lived constraints and trade-offs for encoding, snapshots, search, and more.
- **[Accessibility](docs/accessibility.md)** — current capabilities, known gaps, and direction.
- **[Release checklist](docs/release-checklist.md)** — version, validation, packaging, and artifact checks.
- **[Contributing](CONTRIBUTING.md)** — commit conventions, local gates, and documentation rules.

## Contributing

Run all four gates before committing:

```powershell
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
$env:RUSTDOCFLAGS = "-D warnings"; cargo doc --locked --workspace --no-deps
```

Do not commit test fixtures or temporary files. Every behavior change needs at least one regression test, preferably in the core crate. Writing, commit granularity, and release rules are in [CONTRIBUTING.md](CONTRIBUTING.md). Local ledgers, daily work logs, and personal operating notes are not versioned.

## License

Licensed under `Apache-2.0` (see [LICENSE-APACHE](LICENSE-APACHE)).
