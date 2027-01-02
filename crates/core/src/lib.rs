//! editpad-core：Editpad 的纯逻辑层。
//!
//! 零 GUI 依赖——文档模型、编码加载、搜索、设置持久化都在这里，
//! 方便单独测试，将来做终端版时也能直接复用。

pub mod align;
pub mod brackets;
pub mod case_fold;
pub mod cjk;
pub mod document;
pub mod encoding;
pub mod error;
pub mod file_history;
pub mod find_in_files;
pub mod highlight;
pub mod indent;
pub mod json;
pub mod lang;
pub mod line_diff;
pub mod loader;
pub mod markdown;
mod markdown_entities;
pub mod md_edit;
pub mod md_outline;
pub mod md_table;
pub mod pairing;
pub mod paths;
pub mod saver;
pub mod search;
pub mod settings;
pub mod snapshot;
pub mod snapshot_delta;
pub mod stats;
pub(crate) mod syntaxes;
#[cfg(test)]
pub(crate) mod test_scratch;
pub mod toolkit;

pub use brackets::{bracket_kind, scan_forward, BRACKET_PAIRS, MAX_BRACKET_SCAN_CHARS};
pub use case_fold::case_fold_eq;
pub use cjk::{normalize_cjk_punctuation, space_cjk_latin};
pub use document::{trim_line_breaks, Document, LineEnding};
pub use encoding::{ByteOrder, TextEncoding};
pub use error::CoreError;
pub use find_in_files::{
    filter_whole_word_text, find_in_file, find_in_file_with, walk_files, walk_files_filtered,
    FifMatcher, WalkFilter, WalkOutput, IGNORED_DIRS, MAX_SCAN_FILE_BYTES, MAX_WALK_DEPTH,
};
pub use highlight::{
    available_syntax_names, block_comment_delims, first_line_language, line_comment_prefix,
    resolve_fence_language, resolve_language, resolve_language_with, syntax_for_extension,
    syntax_override_lookup, syntax_override_write_key, LazyHighlighter, StyledRun,
};
pub use indent::{
    dominant_indent, enter_action, enter_plan, indent_unit_for, indent_unit_with,
    manual_indent_unit, strip_one_indent, tab_stop_advance, tab_stop_after, EnterAction,
    EnterFacts, EnterPlan, EnterProbe, IndentUnit, FALLBACK_INDENT_COLS, INDENT_SAMPLE_LINES,
    MAX_INDENT_STEP,
};
pub use json::{format_json, validate_json, JsonError};
pub use lang::{
    fmt_bookmark_total, fmt_core_error, fmt_deferred_close_warn, fmt_deferred_discard_confirm,
    fmt_deferred_over_budget, fmt_deferred_read_failed, fmt_deferred_save_all_note,
    fmt_deferred_single_over, fmt_deferred_tab_close_warn, fmt_fif_failed, fmt_fif_panel_title,
    fmt_fif_replace_applied, fmt_fif_replace_failed, fmt_fif_replace_preview, fmt_fif_summary,
    fmt_file_hits, fmt_find_counter, fmt_font_picker_more, fmt_hits_capped, fmt_match_counter,
    fmt_match_total, fmt_page_count, fmt_replaced, fmt_replaced_in_tabs, fmt_restore_deferred_note,
    fmt_restore_note, fmt_save_all, fmt_save_all_progress, fmt_selection, fmt_size_mib, fmt_suffix,
    fmt_wrapped, untitled_prefix, Key, Lang, LangOption, LANG_NAME_EN, LANG_NAME_ZH_CN,
};
pub use line_diff::{
    changed_lines, changed_lines_in, classify_changed_lines, classify_marks, line_key, DiffBudget,
    DiffQuality, LineDiff, MarkKind, CHANGE_GAP_MERGE, DIFF_MAX_LCS_CELLS, DIFF_MAX_MIDDLE_LINES,
    DIFF_MAX_TOTAL_BYTES,
};
pub use loader::{
    decode, load_document_streaming, load_document_streaming_cancelable,
    load_document_streaming_with_encoding, load_document_streaming_with_encoding_cancelable,
    load_file, load_file_streaming, LoadProgress, LoadedDocument, LoadedText,
};
pub use pairing::{
    closer_for, opener_for, pair_action, pair_deletes_whole_pair, PairAction, PairProbe, AUTO_PAIRS,
};
pub use paths::{
    data_root, data_root_for, data_root_for_base, instance_mutex_name, lexical_path_key, logs_dir,
    normalized_path_key, pending_open_path,
};
pub use saver::{
    file_stamp, save_atomic, save_document_atomic, save_document_encoded,
    save_document_with_encoding, save_document_with_encoding_checked, EncodeNotice, ExpectedStamp,
    FileStamp, SaveEncoding,
};
pub use search::{
    compile_regex, expand_regex_at, filter_whole_word, find_all, find_all_document,
    find_all_document_limited, find_all_regex, find_all_regex_compiled, find_all_regex_document,
    find_all_regex_document_limited, for_each_line, is_line_break, is_word_char, line_break_units,
    literal_matches_whole_text, next_from, prev_from, replace_all, replace_all_document,
    replace_all_regex, replace_all_word, trim_end_line_breaks, MatchPos, LINE_BREAK_CHARS,
};
pub use settings::{
    normalize_combo, normalize_settings_page, RecentView, Settings, SettingsRead, EXIT_MODE_ASK,
    EXIT_MODE_SNAPSHOT, SETTINGS_PAGES, SETTINGS_PAGE_ABOUT, SETTINGS_PAGE_APPEARANCE,
    SETTINGS_PAGE_FONT, SETTINGS_PAGE_HOTKEYS, SETTINGS_PAGE_SAVE, SETTINGS_PAGE_SESSION,
};
pub use snapshot::{
    clear_session, enforce_quota, heartbeat_page_selected, idle_heartbeat_page_selected,
    read_manifest, read_page, read_page_report, snapshot_dir, write_heartbeat_session,
    write_session, HeartbeatPage, HeartbeatWrite, PageRestore, SessionManifest, SessionPage,
    SessionTab, HEARTBEAT_MAX_PAGE_BYTES, IDLE_HEARTBEAT_FORCE_SECS, IDLE_HEARTBEAT_MAX_PAGE_BYTES,
    IDLE_HEARTBEAT_MIN_IDLE_SECS, JOURNAL_COMPACT_MIN_BYTES, JOURNAL_MAX_SEGMENTS,
    SNAPSHOT_QUOTA_BYTES,
};
pub use stats::{is_han, TextStats};
