//! 多光标同步编辑的统一批量引擎（跨行版本）。
//!
//! 每个光标先把本次操作规划成“原文档区间 + 插入文本 + 插入文本内的落点”，
//! 全部校验通过后才按区间从后往前应用；任何冲突都整批放弃，由调用方回退单光标。
//! 单次用户操作只取一个快照；书签迁移复用单光标编辑的同一份实现。

use super::*;

/// 多光标回车采用的续写模式（由应用层按键分支按页面与设置选定）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnterMode {
    Plain,
    Smart,
    Markdown,
}

/// 单光标回车的一份纯规划：替换原文档的 `[start, end)`，写入已归一行尾的文本，
/// 落点相对插入文本起点偏移 `caret` 个字符。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnterEdit {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) text: String,
    pub(crate) caret: usize,
}

/// 多光标同步编辑的操作种类。
pub(crate) enum MultiEditKind<'a> {
    /// 在各光标处插入同一段文本（有选区 = 替换选区）
    Insert(&'a str),
    /// 在各光标处回车，按各自所在行与页面模式独立规划
    Enter(EnterMode),
    /// 退格：有选区删选区，无选区删前一字符；行首合并上一行
    Backspace,
    /// 前向删除：有选区删选区，无选区删后一字符；行尾合并下一行
    Delete,
}

struct Slot {
    cursor: CursorPos,
    anchor: Option<CursorPos>,
    point: usize,
}

struct PlannedEdit {
    owner: usize,
    start: usize,
    end: usize,
    text: String,
    caret: usize,
}

impl EditorCore {
    fn slot_offset(&self, at: CursorPos) -> usize {
        let line = at.line.min(self.doc.line_count().saturating_sub(1));
        let col = at.col.min(self.line_display_len(line));
        self.doc.line_to_char(line) + col
    }

    fn offset_pos(&self, offset: usize) -> CursorPos {
        let at = offset.min(self.doc.text_len());
        let line = self.doc.char_to_line(at);
        CursorPos {
            line,
            col: at - self.doc.line_to_char(line),
        }
    }

    fn offset_before_break(&self, at: usize) -> usize {
        if at >= 2 && self.doc.slice_text(at - 2, at) == "\r\n" {
            at - 2
        } else {
            at - 1
        }
    }

    fn offset_after_break(&self, at: usize) -> usize {
        if self.char_at(at) == Some('\r') && self.char_at(at + 1) == Some('\n') {
            at + 2
        } else {
            at + 1
        }
    }

    /// 多光标同步编辑总入口。`None` = 当前不适用或规划冲突（冲突时已折叠为
    /// 单光标，正文一字未动，调用方继续走单光标路径）；`Some(changed)` = 批量
    /// 路径已接手（空插入或全体无操作为 `Some(false)`）。
    pub(crate) fn multi_edit(&mut self, kind: MultiEditKind<'_>) -> Option<bool> {
        if !self.has_multi() {
            return None;
        }
        self.clear_vertical_goal();
        let normalized_insert = match &kind {
            MultiEditKind::Insert(text) => Some(self.doc.line_ending().normalize(text)),
            _ => None,
        };
        if normalized_insert.as_deref() == Some("") {
            return Some(false);
        }
        let mut slots: Vec<Slot> = Vec::with_capacity(1 + self.extra_cursors.len());
        let main_point = self.slot_offset(self.cursor);
        slots.push(Slot {
            cursor: self.cursor,
            anchor: self.anchor,
            point: main_point,
        });
        for ec in &self.extra_cursors {
            slots.push(Slot {
                cursor: ec.cursor,
                anchor: ec.anchor,
                point: self.slot_offset(ec.cursor),
            });
        }
        let mut edits: Vec<PlannedEdit> = Vec::with_capacity(slots.len());
        for (i, slot) in slots.iter().enumerate() {
            let selection = self.cursor_selection_offsets(slot.anchor, slot.cursor);
            match &kind {
                MultiEditKind::Insert(_) => {
                    let (start, end) = selection.unwrap_or((slot.point, slot.point));
                    let text = normalized_insert.clone().unwrap_or_default();
                    let caret = text.chars().count();
                    edits.push(PlannedEdit {
                        owner: i,
                        start,
                        end,
                        text,
                        caret,
                    });
                }
                MultiEditKind::Enter(mode) => {
                    let plan = self.plan_enter_edit(slot.cursor, slot.anchor, *mode);
                    edits.push(PlannedEdit {
                        owner: i,
                        start: plan.start,
                        end: plan.end,
                        text: plan.text,
                        caret: plan.caret,
                    });
                }
                MultiEditKind::Backspace => {
                    let range = match selection {
                        Some((start, end)) => Some((start, end)),
                        None if slot.cursor.col > 0 => {
                            Some((slot.point.saturating_sub(1), slot.point))
                        }
                        None if slot.point > 0 => {
                            Some((self.offset_before_break(slot.point), slot.point))
                        }
                        None => None,
                    };
                    if let Some((start, end)) = range {
                        edits.push(PlannedEdit {
                            owner: i,
                            start,
                            end,
                            text: String::new(),
                            caret: 0,
                        });
                    }
                }
                MultiEditKind::Delete => {
                    let range = match selection {
                        Some((start, end)) => Some((start, end)),
                        None => {
                            let body_len = self.line_display_len(slot.cursor.line);
                            if slot.cursor.col < body_len {
                                Some((slot.point, slot.point + 1))
                            } else if slot.point < self.doc.text_len() {
                                Some((slot.point, self.offset_after_break(slot.point)))
                            } else {
                                None
                            }
                        }
                    };
                    if let Some((start, end)) = range {
                        edits.push(PlannedEdit {
                            owner: i,
                            start,
                            end,
                            text: String::new(),
                            caret: 0,
                        });
                    }
                }
            }
        }
        edits.sort_by_key(|e| (e.start, e.end));
        let mut conflict = false;
        for w in edits.windows(2) {
            if w[0].end > w[1].start || (w[0].start == w[1].start && w[0].end != w[1].end) {
                conflict = true;
                break;
            }
        }
        if !conflict {
            for edit in &edits {
                if edit.start == edit.end {
                    continue;
                }
                for (i, slot) in slots.iter().enumerate() {
                    // 落点贴在替换区间起点是合法的相邻边界（主选区终点紧挨
                    // 附加选区起点）；只有严格落在区间内部才吞掉别人的光标。
                    if i != edit.owner && slot.point > edit.start && slot.point < edit.end {
                        conflict = true;
                        break;
                    }
                }
                if conflict {
                    break;
                }
            }
        }
        if conflict {
            self.collapse_multi();
            return None;
        }
        if edits.is_empty() {
            return Some(false);
        }
        let single_char = matches!(&kind, MultiEditKind::Insert(_))
            && normalized_insert.as_ref().is_some_and(|t| {
                let mut it = t.chars();
                matches!(it.next(), Some(c) if !editpad_core::is_line_break(c))
                    && it.next().is_none()
            });
        let all_zero_width = edits.iter().all(|e| e.start == e.end);
        let starts: Vec<usize> = edits.iter().map(|e| e.start).collect();
        let merges = single_char
            && all_zero_width
            && edits.len() == slots.len()
            && self.typing_run_multi.as_ref() == Some(&starts);
        if !merges {
            self.snapshot();
        }
        self.typing_run = None;
        for edit in edits.iter().rev() {
            self.replace_char_range_preserving_bookmarks(edit.start, edit.end, &edit.text);
        }
        let mut shift: i64 = 0;
        let mut slot_offsets: Vec<Option<usize>> = vec![None; slots.len()];
        for edit in &edits {
            let final_start = (edit.start as i64 + shift).max(0) as usize;
            let inserted = edit.text.chars().count();
            slot_offsets[edit.owner] = Some(final_start + edit.caret.min(inserted));
            shift += inserted as i64 - (edit.end - edit.start) as i64;
        }
        for (i, slot) in slots.iter().enumerate() {
            if slot_offsets[i].is_some() {
                continue;
            }
            let mut off = slot.point as i64;
            for edit in &edits {
                if slot.point >= edit.end {
                    off += edit.text.chars().count() as i64 - (edit.end - edit.start) as i64;
                }
            }
            slot_offsets[i] = Some(off.max(0) as usize);
        }
        let total = self.doc.text_len();
        let main_off = slot_offsets[0].unwrap_or(0).min(total);
        self.cursor = self.offset_pos(main_off);
        self.anchor = None;
        let mut extra_offsets: Vec<usize> = slot_offsets
            .iter()
            .skip(1)
            .map(|o| o.unwrap_or(0).min(total))
            .filter(|&o| o != main_off)
            .collect();
        extra_offsets.sort_unstable();
        extra_offsets.dedup();
        self.extra_cursors = extra_offsets
            .into_iter()
            .map(|off| ExtraCursor {
                cursor: self.offset_pos(off),
                anchor: None,
            })
            .collect();
        let ends: Vec<usize> = slot_offsets
            .iter()
            .filter_map(|o| *o)
            .map(|o| o.min(total))
            .collect();
        let mut ends = ends;
        ends.sort_unstable();
        self.typing_run_multi = if single_char && all_zero_width && edits.len() == slots.len() {
            Some(ends)
        } else {
            None
        };
        let min_start = edits.iter().map(|e| e.start).min().unwrap_or(0);
        self.invalidate_highlight_from(min_start);
        self.ensure_visible();
        Some(true)
    }
}
