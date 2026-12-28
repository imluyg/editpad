use super::metrics::leading_indent_cols_of_with_width;
use super::scrollbars::{wrap_sb_reserve_needed, VScrollbar};
use super::*;

impl EditorCore {
    pub fn select_all(&mut self) {
        self.break_typing(); // P37：选区变更打断组
        self.goal_px = None; // 第 73 轮 ⑯：选区变更 = 非竖向操作
        self.clear_block(); // 第 67 轮：块态与单选区互斥
        self.collapse_multi(); // B10：全选重置为单光标（白名单外动作）
        let last = self.doc.line_count().saturating_sub(1);
        self.anchor = Some(CursorPos::default());
        self.cursor = CursorPos {
            line: last,
            col: self.line_display_len(last),
        };
        self.ensure_visible();
    }

    /// 当前选区文本（无选区或零宽返回 None）。
    pub fn selected_text(&self) -> Option<String> {
        // 零宽那一格不必在这里再判一次：`selection_offsets` 已经把空区间收掉（P461）
        let (start_off, end_off) = self.selection_offsets()?;
        Some(self.doc.slice_text(start_off, end_off))
    }

    /// 选区的字符偏移区间（有序）。**空区间返回 `None`**——见 [`Self::has_selection`]。
    pub(crate) fn selection_offsets(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        let (a, b) = if (anchor.line, anchor.col) <= (self.cursor.line, self.cursor.col) {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };
        let start = self.doc.line_to_char(a.line) + a.col.min(self.line_display_len(a.line));
        let end = self.doc.line_to_char(b.line) + b.col.min(self.line_display_len(b.line));
        let (lo, hi) = (start.min(end), end.max(start));
        // P461：`anchor` 是**存储**，不是"有选区"这件事本身。`End`→`Shift+Left`→
        // `Shift+Right` 之后屏幕上高亮已经消失、锚点却还与光标同位，而过去这里返回
        // `Some((x,x))` ⇒ "有没有选区"在应用层留下三把尺（`anchor.is_some()`／
        // `selection_offsets().is_some()`／`s < e`），同一个落点按 Tab 会把制表符插到
        // **行首**（`abc` → `\tabc`）。收成一把：空区间＝没有选区。
        // ⚠️ 这条闸不只服务编辑器：`tests::find::p70_...` 的"零宽命中在光标处展开替换"
        // 也依赖这里返回 `None`（探针实测＝摘掉它那一格红），别把它当防御性代码删掉。
        if lo == hi {
            return None;
        }
        Some((lo, hi))
    }

    /// 「这一屏上有没有**看得见**的选区」的唯一尺子（P461）。
    ///
    /// 判据只有一条：偏移区间非空。谁要问"有选区吗"就问这里，不许再抄
    /// `anchor.is_some()`——那是状态存储的形状，不是用户看到的形状。
    pub(crate) fn has_selection(&self) -> bool {
        self.selection_offsets().is_some()
    }

    /// 光标邻接括号与其配对位置（渲染高亮与跳转共用的查询，带缓存）。
    ///
    /// 邻接口径：光标**右侧**字符是括号优先（光标停在括号前），否则看
    /// **左侧**字符（光标停在括号后）。返回 `(括号偏移, 配对偏移)`——
    /// 全文字符偏移口径（CRLF 的 `\r` 计 1 字符）。无邻接括号 / 扫描
    /// 超上限 / 未配平 → None。
    pub fn bracket_match(&self) -> Option<(usize, usize)> {
        let key = self.cursor;
        if let Some(hit) = self.bracket_cache.borrow().as_ref() {
            if hit.0 == key {
                return hit.1;
            }
        }
        let result = self.bracket_match_uncached();
        *self.bracket_cache.borrow_mut() = Some((key, result));
        result
    }

    /// [`Self::bracket_match`] 的无缓存实现。
    pub(crate) fn bracket_match_uncached(&self) -> Option<(usize, usize)> {
        let off = self.doc.line_to_char(self.cursor.line)
            + self.cursor.col.min(self.line_display_len(self.cursor.line));
        // 右侧字符优先，其次左侧；char_at 越界返回 None 天然覆盖文档尾
        let probe = self
            .char_at(off)
            .and_then(bracket_kind)
            .map(|k| (off, k))
            .or_else(|| {
                (off > 0)
                    .then(|| self.char_at(off - 1))
                    .flatten()
                    .and_then(bracket_kind)
                    .map(|k| (off - 1, k))
            });
        let (boff, (open, close, is_open)) = probe?;
        let other = if is_open {
            boff + scan_forward(open, close, self.doc.chars_from(boff + 1))?
        } else {
            boff - self.scan_backward_chunks(boff, open, close)?
        };
        Some((boff, other))
    }

    /// 反向括号扫描（第 61 轮）：`boff` 处是**闭**括号，向文档头找配对
    /// 开括号，返回**含端字符距离**（`配对偏移 = boff - 返回值`）。
    ///
    /// 实现注记：ropey 1.6 的字符迭代器不支持反向（Chars 非
    /// DoubleEndedIterator），故按 64K 字符分块取切片、块内逆序计数——
    /// 缓冲有界（块大小 × 1），不产生全文 String；总步数受
    /// [`MAX_BRACKET_SCAN_CHARS`] 封顶（与正向同口径）。
    pub(crate) fn scan_backward_chunks(
        &self,
        boff: usize,
        open: char,
        close: char,
    ) -> Option<usize> {
        const CHUNK: usize = 65536;
        let mut consumed = 0usize;
        let mut depth = 1usize;
        let mut buf: Vec<char> = Vec::with_capacity(CHUNK.min(boff));
        let mut end = boff;
        loop {
            let start = end.saturating_sub(CHUNK);
            buf.clear();
            buf.extend(self.doc.slice_text(start, end).chars());
            for &c in buf.iter().rev() {
                consumed += 1;
                if consumed > MAX_BRACKET_SCAN_CHARS {
                    return None;
                }
                if c == close {
                    depth += 1;
                } else if c == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some(consumed);
                    }
                }
            }
            if start == 0 {
                return None;
            }
            end = start;
        }
    }

    /// 跳到配对括号的另一侧。光标停在括号前 → 落到配对括号后；停在
    /// 括号后 → 落到配对括号前（保持「相对括号同侧」的手感，来回按即
    /// 在两侧往返）。无邻接括号/无匹配返回 false 不动。纯光标移动：
    /// 不产生快照，按 P37 口径打断打字组，按 P312 口径记出发点。
    pub fn jump_to_matching_bracket(&mut self) -> bool {
        let Some((boff, other)) = self.bracket_match() else {
            return false;
        };
        // B10：跳转重置为单光标（白名单外动作，与 select_span 同口径）
        self.collapse_multi();
        let cursor_off = self.doc.line_to_char(self.cursor.line) + self.cursor.col;
        let target = if cursor_off <= boff { other + 1 } else { other };
        let target = target.min(self.doc.text_len());
        let line = self.doc.char_to_line(target);
        let col = target - self.doc.line_to_char(line);
        self.note_nav_origin(); // P312：配对括号也是跳远处，改光标前先记出发点
        self.break_typing();
        self.anchor = None;
        self.cursor = CursorPos { line, col };
        self.ensure_visible();
        true
    }

    /// 应用光标移动；`extend` 为 true 时保持锚点形成选区。
    pub fn apply_motion(&mut self, motion: Motion, extend: bool) {
        // B10：多光标态仅行内 Left/Right（不扩展）保持存活——附加光标
        // 逐个步进（触行界折叠该光标），主光标走既有完整语义；其余动
        // 作（竖向/Home/End/词导航…）折叠后走单光标既有路径。
        if self.has_multi() {
            if !extend {
                match motion {
                    Motion::Left => {
                        self.break_typing();
                        self.clear_vertical_goal();
                        // B10 二期补的口径：非扩展移动先塌掉主光标选区，
                        // 与本方法末尾那条单光标分支一致。漏掉这一步，提前
                        // return 就绕过了它 ⇒ 按一次左箭头再打字替掉的是
                        // "选区 + 一个字符"。
                        self.anchor = None;
                        if let Some(left) = self.step_main_horizontal(false) {
                            self.cursor = left;
                        }
                        self.multi_step_horizontal(false);
                        self.ensure_visible();
                        return;
                    }
                    Motion::Right => {
                        self.break_typing();
                        self.clear_vertical_goal();
                        self.anchor = None; // 同上（Left 那条注释讲的同一件事）
                        if let Some(right) = self.step_main_horizontal(true) {
                            self.cursor = right;
                        }
                        self.multi_step_horizontal(true);
                        self.ensure_visible();
                        return;
                    }
                    _ => {}
                }
            }
            self.collapse_multi();
        }
        self.break_typing(); // P37：光标移动打断组
        self.clear_block(); // 第 67 轮：键盘移动退出块态（块内编辑走专属分支）
        if extend && self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        if !extend {
            self.anchor = None;
        }
        self.move_local(motion);
        self.ensure_visible();
    }

    /// B10：主光标行内一步（与附加光标同一「行界即折叠」口径——行首
    /// Left / 行尾 Right 返回 None，由调用方决定折叠或保持）。独立于
    /// move_local 的跨行语义：多光标态所有光标统一行内步进口径。
    fn step_main_horizontal(&mut self, right: bool) -> Option<CursorPos> {
        let len = self.line_display_len(self.cursor.line);
        let col = self.cursor.col;
        if right {
            if col < len {
                Some(CursorPos {
                    line: self.cursor.line,
                    col: col + 1,
                })
            } else {
                None
            }
        } else if col > 0 {
            Some(CursorPos {
                line: self.cursor.line,
                col: col - 1,
            })
        } else {
            None
        }
    }

    pub(crate) fn move_local(&mut self, motion: Motion) {
        let page_rows = ((self.viewport_h / self.line_height()) as usize).max(1);
        let last_line = self.doc.line_count().saturating_sub(1);

        // 第 73 轮 ⑯：软换行开态，Up/Down/PageUp/PageDown 按视觉行行走
        // （goal-column 口径）；其余动作为非竖向操作，先清 goal
        if self.wrap.borrow().enabled {
            match motion {
                Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown => {
                    let Some((line, col)) = self.vertical_target(motion, page_rows) else {
                        return;
                    };
                    self.cursor = CursorPos {
                        line,
                        col: col.min(self.line_display_len(line)),
                    };
                    return;
                }
                _ => self.goal_px = None,
            }
        }

        match motion {
            Motion::Left => {
                self.goal_px = None;
                if self.cursor.col > 0 {
                    self.cursor.col -= 1;
                } else if self.cursor.line > 0 {
                    self.cursor.line -= 1;
                    self.cursor.col = self.line_display_len(self.cursor.line);
                }
            }
            Motion::Right => {
                self.goal_px = None;
                if self.cursor.col < self.line_display_len(self.cursor.line) {
                    self.cursor.col += 1;
                } else if self.cursor.line < last_line {
                    self.cursor.line += 1;
                    self.cursor.col = 0;
                }
            }
            Motion::Up => {
                if self.cursor.line > 0 {
                    self.cursor.line -= 1;
                    self.cursor.col = self.cursor.col.min(self.line_display_len(self.cursor.line));
                }
            }
            Motion::Down => {
                if self.cursor.line < last_line {
                    self.cursor.line += 1;
                    self.cursor.col = self.cursor.col.min(self.line_display_len(self.cursor.line));
                }
            }
            Motion::Home => {
                self.goal_px = None;
                // P134（路线图 C8）：软换行开态到**视觉行**首（主流
                // wrapping-aware 口径）；关态恒等退化为逻辑行首
                let (line, seg_start, seg_end) = if self.wrap_enabled() {
                    let v = self.visual_row_of(self.cursor.line, self.cursor.col);
                    let (line, _, seg_start, seg_end) = self.locate_visual(v);
                    (line, seg_start, seg_end)
                } else {
                    (self.cursor.line, 0, self.line_display_len(self.cursor.line))
                };
                // P311（智能 Home）：在「缩进后的第一个非空白」与「真行首」两档
                // 之间切换（对标项目 A 的 Smart Home 口径）。判据**无状态**——只看
                // 当前列落在哪一档，所以鼠标点一下再按 Home 不会有"上次按到哪"的
                // 错觉；行首无缩进（或整行皆空白）时两档重合，落点与改前逐字相同。
                // Alt+Home（LogicalHome）仍是"直达逻辑行首"，不受影响。
                let indent = self
                    .first_non_blank_col(line)
                    .map(|i| i.clamp(seg_start, seg_end))
                    .unwrap_or(seg_start);
                let col = self.cursor.col;
                self.cursor.line = line;
                self.cursor.col = if col == seg_start || col > indent {
                    indent
                } else {
                    seg_start
                };
            }
            Motion::End => {
                self.goal_px = None;
                // P134（C8）：开态到视觉行尾（末段 = 逻辑行尾，段末列已
                // 按 line_text 剥 EOL 口径，与 line_display_len 一致）
                if self.wrap_enabled() {
                    let v = self.visual_row_of(self.cursor.line, self.cursor.col);
                    let (line, _, _, seg_end) = self.locate_visual(v);
                    self.cursor.line = line;
                    self.cursor.col = seg_end;
                } else {
                    self.cursor.col = self.line_display_len(self.cursor.line)
                }
            }
            // P134（C8）：逻辑行首/尾（Alt+Home/End）——开态穿越折行段
            // 直达逻辑行边界，关态与 Home/End 恒等
            Motion::LogicalHome => {
                self.goal_px = None;
                self.cursor.col = 0
            }
            Motion::LogicalEnd => {
                self.goal_px = None;
                self.cursor.col = self.line_display_len(self.cursor.line)
            }
            Motion::PageUp => {
                self.cursor.line = self.cursor.line.saturating_sub(page_rows);
                self.cursor.col = self.cursor.col.min(self.line_display_len(self.cursor.line));
            }
            Motion::PageDown => {
                self.cursor.line = (self.cursor.line + page_rows).min(last_line);
                self.cursor.col = self.cursor.col.min(self.line_display_len(self.cursor.line));
            }
            Motion::DocStart => {
                self.goal_px = None;
                self.cursor = CursorPos::default()
            }
            Motion::DocEnd => {
                self.goal_px = None;
                self.cursor = CursorPos {
                    line: last_line,
                    col: self.line_display_len(last_line),
                };
            }
            // P122：词级导航（行首空白再往左落列 0，下一拍才跨行）
            Motion::WordLeft | Motion::WordRight => {
                self.goal_px = None;
                if let Some((line, col)) = self.word_neighbor(motion == Motion::WordLeft) {
                    self.cursor = CursorPos { line, col };
                }
            }
        }
    }

    /// P122：从光标出发的词级移动目标（Ctrl+←/→ 与删词共用同一口径）。
    ///
    /// - 词字符 = Unicode 字母数字或 `_`（CJK 连续段视为一个词）；
    /// - 行内先跳过紧邻的空白（空格/Tab），再按「词字符连续段整体一步、
    ///   单个标点一步」前进/后退——与主流编辑器的词移动手感一致；
    /// - 行首再往左 = 上一行行尾，行尾再往右 = 下一行行首（跨行不截断）；
    ///   缩进内再往左落到列 0（下一拍才跨行）；
    /// - 到文档边缘返回 None。返回 `(line, col)`，col 为字符列（与
    ///   `CursorPos` 同口径）。
    pub(crate) fn word_neighbor(&self, left: bool) -> Option<(usize, usize)> {
        fn is_word_char(c: char) -> bool {
            c.is_alphanumeric() || c == '_'
        }
        let count = self.doc.line_count();
        let (line, col) = (self.cursor.line, self.cursor.col);
        let body_len = self.line_display_len(line);
        let start = self.doc.line_to_char(line);
        if left {
            if col == 0 {
                return if line == 0 {
                    None
                } else {
                    Some((line - 1, self.line_display_len(line - 1)))
                };
            }
            let mut o = start + col;
            while o > start {
                match self.char_at(o - 1) {
                    Some(' ') | Some('\t') => o -= 1,
                    _ => break,
                }
            }
            if o == start {
                return Some((line, 0)); // 行内只剩空白：落列 0
            }
            if self.char_at(o - 1).is_some_and(is_word_char) {
                while o > start && self.char_at(o - 1).is_some_and(is_word_char) {
                    o -= 1;
                }
            } else {
                o -= 1; // 单个标点一步
            }
            Some((line, o - start))
        } else {
            if col >= body_len {
                return if line + 1 < count {
                    Some((line + 1, 0))
                } else {
                    None
                };
            }
            let end = start + body_len;
            let mut o = start + col;
            while o < end {
                match self.char_at(o) {
                    Some(' ') | Some('\t') => o += 1,
                    _ => break,
                }
            }
            if o == end {
                return if line + 1 < count {
                    Some((line + 1, 0))
                } else {
                    Some((line, body_len))
                };
            }
            if self.char_at(o).is_some_and(is_word_char) {
                while o < end && self.char_at(o).is_some_and(is_word_char) {
                    o += 1;
                }
            } else {
                o += 1;
            }
            Some((line, o - start))
        }
    }

    /// 跳转到第 `line_1based` 行行首（1 起）。
    pub fn jump_to_line(&mut self, line_1based: usize) {
        self.break_typing(); // P37：跳转打断组
        self.goal_px = None; // 第 73 轮 ⑯：跳转 = 非竖向操作
        self.note_nav_origin(); // P312：跳走之前先把出发点记进历史
        let target = (line_1based.saturating_sub(1)).min(self.doc.line_count().saturating_sub(1));
        self.anchor = None;
        self.cursor = CursorPos {
            line: target,
            col: 0,
        };
        self.ensure_visible();
    }

    // ---------- P312（路线图 C11）：光标跳转历史 ----------

    /// 历史栈上限（每页一份）。200 条 ≈ 4.8 KB，够覆盖"翻着看日志来回跳"
    /// 一整天；再深就只是把内存换成没人会去按的按键。
    pub(crate) const NAV_HISTORY_CAP: usize = 200;

    /// 记一次「跳之前的落点」。三条规则让它不会被按两下方向键就冲满：
    /// ①与栈顶相同 ⇒ 跳过（连续两次从同一处跳走只算一个出发点）；
    /// ②新的跳转会清空前进栈（与浏览器同口径）；
    /// ③超上限丢最旧。
    pub(crate) fn note_nav_origin(&mut self) {
        let at = self.cursor;
        if self.nav_back.last() == Some(&at) {
            return;
        }
        self.nav_fwd.clear();
        self.nav_back.push(at);
        if self.nav_back.len() > Self::NAV_HISTORY_CAP {
            self.nav_back.remove(0);
        }
    }

    /// Alt+← 的实现：弹回上一个出发点。栈空 ⇒ false 且原地不动（静默 no-op，
    /// 与主流编辑器一致——"没地方可去"不需要一句状态栏来打扰）。
    pub fn nav_back(&mut self) -> bool {
        let Some(target) = self.nav_back.pop() else {
            return false;
        };
        // 当前落点压进前进栈，供 Alt+→ 弹回（同一处不重复记）
        if self.nav_fwd.last() != Some(&self.cursor) {
            self.nav_fwd.push(self.cursor);
            if self.nav_fwd.len() > Self::NAV_HISTORY_CAP {
                self.nav_fwd.remove(0);
            }
        }
        self.apply_nav_target(target)
    }

    /// Alt+→ 的实现：前进到刚被 [`Self::nav_back`] 离开的落点。
    pub fn nav_forward(&mut self) -> bool {
        let Some(target) = self.nav_fwd.pop() else {
            return false;
        };
        if self.nav_back.last() != Some(&self.cursor) {
            self.nav_back.push(self.cursor);
            if self.nav_back.len() > Self::NAV_HISTORY_CAP {
                self.nav_back.remove(0);
            }
        }
        self.apply_nav_target(target)
    }

    /// 两条历史跳转的公共收尾：夹紧到文档范围、清选区、打断打字组。
    fn apply_nav_target(&mut self, target: CursorPos) -> bool {
        self.break_typing();
        self.goal_px = None;
        self.anchor = None;
        let line = target.line.min(self.doc.line_count().saturating_sub(1));
        self.cursor = CursorPos {
            line,
            col: target.col.min(self.line_display_len(line)),
        };
        self.ensure_visible();
        true
    }

    /// 跳转到第 `line_1based` 行的第 `col_1based` 列（都从 1 起）。
    /// 行列越界一律夹紧而不是拒绝（行夹紧由 [`Self::jump_to_line`] 负责，
    /// 列夹到该行行尾）——「转到行:列」是定位工具，报错过界没有意义。
    pub fn jump_to_line_col(&mut self, line_1based: usize, col_1based: usize) {
        self.jump_to_line(line_1based);
        let line = self.cursor.line;
        self.cursor.col = col_1based
            .saturating_sub(1)
            .min(self.line_display_len(line));
        self.ensure_visible();
    }

    /// 会话恢复的无副作用定位入口（P30）：把光标与滚动放回上次退出时的位置。
    ///
    /// 与编辑/移动入口的区别：不产生撤销快照、不触发置脏、不唤醒光标闪烁；
    /// 行列越界夹紧到文档范围，滚动值先消毒（非有限归零）再按行程钳制。
    /// 视口尺寸在首次布局前未知——此处只做行数域的宽松钳制，
    /// 像素级精钳制由布局后的 [`Self::set_viewport_height`] 收口。
    pub fn restore_view(&mut self, line: usize, col: usize, scroll_top: f32, scroll_left: f32) {
        self.break_typing(); // P37：定位打断组（会话恢复/最近文件定位路径）
        self.goal_px = None; // 第 73 轮 ⑯：恢复定位 = 非竖向操作
        let last = self.doc.line_count().saturating_sub(1);
        let line = line.min(last);
        // 列按显示口径夹紧（行尾 \r 不计，与光标移动语义一致）
        let col = col.min(self.line_display_len(line));
        self.anchor = None;
        self.cursor = CursorPos { line, col };
        self.scroll_top = if scroll_top.is_finite() {
            scroll_top
        } else {
            0.0
        };
        self.scroll_left = if scroll_left.is_finite() {
            scroll_left
        } else {
            0.0
        };
        self.clamp_scroll();
        self.clamp_scroll_horizontal();
    }

    pub fn scroll_by_lines(&mut self, lines: f32) {
        self.scroll_top = (self.scroll_top - lines).max(0.0);
        self.clamp_scroll();
        // P53：滚动即活动——竖直滚动条点亮（淡出中的条立即回全显）
        self.touch_scrollbar_activity();
    }

    /// 拖选时视口边缘的自动滚动量（打磨项）：
    /// 返回 `(列增量, 行增量)`——语义与 `scroll_by_columns` /
    /// `scroll_by_lines` 的入参一致（行增量为负 = 视口向文档尾推进）。
    ///
    /// 指针进入控件四缘的窄带即产生滚动，越深入越快（线性放大）；
    /// 位于安全区返回 (0, 0)。事件驱动方案：仅鼠标移动时推进，
    /// 无定时器参与（已知取舍：指针完全静止时不滚动）。
    pub fn edge_scroll_delta(
        &self,
        local_x: f32,
        local_y: f32,
        widget_w: f32,
        widget_h: f32,
    ) -> (f32, f32) {
        const ZONE: f32 = 32.0;

        // 强度 ∈ (0,1]：越贴近边缘滚得越快
        fn strength(dist: f32, zone: f32) -> f32 {
            1.0 + ((zone - dist) / zone).max(0.0) * 3.0
        }

        let mut dy = 0.0f32;
        if local_y < ZONE {
            dy = strength(local_y, ZONE) * SCROLL_LINES_PER_NOTCH;
        } else if local_y > widget_h - ZONE {
            dy = -strength(widget_h - local_y, ZONE) * SCROLL_LINES_PER_NOTCH;
        }

        let mut dx = 0.0f32;
        if local_x < ZONE {
            dx = -strength(local_x, ZONE);
        } else if local_x > widget_w - ZONE {
            dx = strength(widget_w - local_x, ZONE);
        }

        (dx, dy)
    }

    /// 横向滚动 `cols` 列（正数向右看更后的内容，P13）。
    /// Shift+滚轮、触控板横向分量、水平滚动条共用本入口。
    pub fn scroll_by_columns(&mut self, cols: f32) {
        let target = self.scroll_left + cols * self.char_width();
        // 巨量滚动时中间量可能溢出为 ±inf：按方向饱和，交给钳制收口
        self.scroll_left = if target.is_finite() {
            target
        } else if cols > 0.0 {
            f32::MAX
        } else {
            f32::MIN
        };
        self.clamp_scroll_horizontal();
        // P54：横向滚动同样点亮滚动条（两条共用一个活动戳，见 draw）
        self.touch_scrollbar_activity();
    }

    pub fn clamp_scroll(&mut self) {
        self.scroll_top = self.scroll_top.max(0.0);
        // 先读一次：`scroll_content_lines` 内部 `ensure_synced` 会把本帧的预算
        // 漂移（视口宽/字号/gutter/滚动条让位）真正落成「整表重置」
        let mut rows_total = self.scroll_content_lines() as f32;
        // ⑤（第 183 轮）：整表重置后「每行暂记 1 段」的 `total()` 系统性偏小。
        // `needs_reconcile` 的注释早就写明「滚动夹紧不得据此定上限」，但当时只有
        // 编辑汇点兑现了这条（它在夹紧前就完成全量对账）。几何变化没有汇点：
        // 虚低上限会把视口打回上方（实测 9 行/真实 43 段的夹具上报 10 ⇒ 上限从
        // 33.9 掉到 1.9，文档末尾再也滚不到）。这里在补齐之前不往下钳，并把
        // 收敛推进一步——任何读总量的路径都经过本函数，窗口会自行闭合。
        let stale = self.wrap.borrow().enabled && self.wrap.borrow().needs_reconcile();
        if stale {
            if !self.reconcile_wrap_step() {
                return;
            }
            rows_total = self.scroll_content_lines() as f32;
        }
        let max = (rows_total - self.viewport_h / self.line_height()).max(0.0);
        // P66：恢复小数滚动位置。P59 的整行对齐（round）是「tiny-skia 对
        // Cached 文本无真裁剪」年代的权宜——半可见行会画出控件边界且部分
        // 重绘清不掉，只能让每行要么完整要么不可见；副作用是滚动永远整行
        // 瞬跳、行号栏钉死在固定槽位（用户反馈「行号不跟随内容移动」）。
        // 现绘制侧改用 start_layer 图层掩码在光栅期硬裁剪一切图元（见
        // draw），半可见行可以安全上屏，滚动回到像素级平滑。
        self.scroll_top = self.scroll_top.min(max + 1.0).max(0.0);
    }

    /// 正文区可视宽度（像素）= 视口宽 − 行号栏宽。
    pub(crate) fn text_viewport_w(&self) -> f32 {
        (self.viewport_w - self.gutter_width()).max(0.0)
    }

    /// 水平行程钳制：左缘不出负，右缘不超出最宽行。
    ///
    /// P45：缩短类编辑/撤销重做后置 [`Self::max_cols_stale`]，这里按
    /// 冷却窗（可重现的限流，避免 50MB 文档每次删除都 O(n) 全扫）惰性
    /// 全量重算——`max_line_cols` 只升不降的旧取舍会让删除超宽行后
    /// 水平滚动条永不消失。重算结果仍取「列模型 ∪ 真实行宽」。
    pub fn clamp_scroll_horizontal(&mut self) {
        // 第 73 轮 ⑯：软换行开态锁水平滚动为 0（设计 §0：hscroll 隐藏、
        // scroll_left 锁 0——折行形态不存在横向行程）
        if self.wrap.borrow().enabled {
            self.scroll_left = 0.0;
            return;
        }
        if self.max_cols_stale {
            let now = std::time::Instant::now();
            if self
                .max_cols_checked
                .is_none_or(|t| now.duration_since(t) >= RECOMPUTE_MAX_COLS_COOLDOWN)
            {
                self.max_cols_checked = Some(now);
                self.recompute_max_line_cols();
                self.max_cols_stale = false;
            }
        }
        // 第 40 轮：真实行宽高水位并取最大——列模型对分数/超宽字形可能
        // 欠估，不补则超宽行（emoji/全宽符号）滚不到头、光标被钳出视口
        let content_w = self.content_width_px();
        let max = (content_w - self.text_viewport_w()).max(0.0);
        if self.scroll_left.is_finite() {
            self.scroll_left = self.scroll_left.clamp(0.0, max);
        } else {
            self.scroll_left = 0.0;
        }
    }

    /// 水平方向的光标可见性：光标像素位置越出左右缘即平移视口。
    pub(crate) fn ensure_visible_horizontal(&mut self) {
        // P450：与 `caret_rect_at` 同一条口径——整行走同帧共享的 memo、字符数走
        // O(1) 行末判定。这一处是**每次按键**的路径（`ensure_visible` 之后），
        // 改前每键物化整行一次、再数两遍（`px_of` 内部一遍）。
        let lens = self.line_display_len(self.cursor.line);
        let text = self.line_text_ref(self.cursor.line);
        let col = self.cursor.col.min(lens);
        // P45：滞后感知——布局新鲜走真实字形位置，滞后回退列模型
        // （实时文本），保证超宽打字立即滚动、不吞字
        let cx = self.px_of_len(self.cursor.line, &text, col, lens);
        let view_w = self.text_viewport_w();
        if view_w <= 0.0 {
            return;
        }
        if cx < self.scroll_left {
            self.scroll_left = cx;
        } else if cx > self.scroll_left + view_w - CARET_WIDTH {
            // 光标竖线本身也要完整可见
            self.scroll_left = cx - view_w + CARET_WIDTH;
        }
        self.clamp_scroll_horizontal();
    }

    pub(crate) fn ensure_visible(&mut self) {
        self.poke_caret();
        let first = self.scroll_top;
        // P66：可见行数按浮点口径（viewport_h / lh）——半可见行现在照常
        // 绘制，光标收敛目标不再依赖「底缘留白 ≤ 一行」的旧假设；小数
        // scroll_top 下 last 为小数，光标行（整数）越过它即触发平移，
        // 收敛结果与整行对齐时代一致且随平滑滚动连续
        let rows_visible = (self.viewport_h / self.line_height()).max(1.0);
        // 第 73 轮 ⑯：软换行开态按视觉行收敛（光标所在段 = 视觉行）
        if self.wrap.borrow().enabled {
            let cur_v = self.visual_row_of(self.cursor.line, self.cursor.col) as f32;
            let last = self.scroll_top + rows_visible - 1.0;
            if cur_v < first {
                self.scroll_top = cur_v;
            } else if cur_v > last {
                self.scroll_top = cur_v - rows_visible + 1.0;
            }
            self.clamp_scroll();
            // P53：视口确实随光标移动才点亮滚动条（行内打字不无谓点亮）
            if (self.scroll_top - first).abs() > f32::EPSILON {
                self.touch_scrollbar_activity();
            }
            return; // 开态无水平行程（scroll_left 恒 0），横向收敛跳过
        }
        let last = self.scroll_top + rows_visible - 1.0;
        let line = self.cursor.line as f32;
        if line < first {
            self.scroll_top = line;
        } else if line > last {
            self.scroll_top = line - rows_visible + 1.0;
        }
        self.clamp_scroll();
        // P53：视口确实随光标移动才点亮滚动条（行内打字不无谓点亮）
        if (self.scroll_top - first).abs() > f32::EPSILON {
            self.touch_scrollbar_activity();
        }
        self.ensure_visible_horizontal();
    }

    /// 第 `line` 行的正文（不含行尾）零拷贝字符流；行号越界 ⇒ 空流。
    ///
    /// 第 207 轮（场景①「打开 50MB 单行日志」）：这一行的正文长度可以直接问
    /// （P284 的 `line_body_len_chars` 是 O(1)），所以量宽度不需要先把整行物化成
    /// `String`——单行文档里"整行"就是整份文件。
    fn line_body_chars(&self, line: usize) -> Box<dyn Iterator<Item = char> + '_> {
        let n = self.doc.line_body_len_chars(line);
        if n == 0 {
            return Box::new(std::iter::empty());
        }
        Box::new(self.doc.chars_from(self.doc.line_to_char(line)).take(n))
    }

    /// P126：首行是否是 `.LOG` 标记（经典记事本行为：这种文件打开时在文末追加时间戳）。
    ///
    /// 第 207 轮（场景①）：这里原先写作 `doc.line_str(0).trim_end_matches(is_control) == ".LOG"`，
    /// 而**每次打开都会无条件跑一遍**——单行超长日志的"第一行"就是整份文件，于是打开一份
    /// 50MB 的单行日志要先多拷贝 50MB 才得出"不是 .LOG"。现在按字符判：先比前四个字符，
    /// 再要求其余正文全是控制字符（与旧写法 `trim_end_matches` 的口径逐字等价），
    /// 两步都在第一个不满足的字符上短路 ⇒ 不再物化整行。
    pub(crate) fn first_line_is_log_marker(&self) -> bool {
        const MARK: &[char] = &['.', 'L', 'O', 'G'];
        let body = self.doc.line_body_len_chars(0);
        if body < MARK.len() {
            return false;
        }
        if self
            .doc
            .slice_text(0, MARK.len())
            .chars()
            .ne(MARK.iter().copied())
        {
            return false;
        }
        self.doc
            .chars_from(MARK.len())
            .take(body - MARK.len())
            .all(char::is_control)
    }

    /// 全量重算最大显示列数（整体换文档时调用；O(n)，加载路径本来 O(n)）。
    pub(crate) fn recompute_max_line_cols(&mut self) {
        let count = self.doc.line_count();
        let mut max = 0usize;
        for line in 0..count {
            let cols =
                display_cols_chars_with_width(self.line_body_chars(line), self.tab_width) as usize;
            if cols > max {
                max = cols;
            }
        }
        self.max_line_cols = max;
    }

    /// 把 `[first_line, last_line]` 内各行宽度并入高水位（编辑后调用）。
    pub(crate) fn raise_max_line_cols(&mut self, lines: std::ops::RangeInclusive<usize>) {
        for line in lines {
            let cols =
                display_cols_chars_with_width(self.line_body_chars(line), self.tab_width) as usize;
            if cols > self.max_line_cols {
                self.max_line_cols = cols;
            }
        }
    }

    /// 当前最大显示列数（测试诊断用；水平滚动条以高水位 × 列宽定行程）。
    #[cfg(test)]
    pub fn max_line_display_cols(&self) -> usize {
        self.max_line_cols
    }

    /// 可见的行号闭区间 [first, last]（已夹紧到文档范围）。
    /// 第 73 轮 ⑯：软换行开态反解为「覆盖可见视觉行的逻辑行区间」。
    pub fn visible_range(&self) -> (usize, usize) {
        let count = self.doc.line_count();
        if self.wrap.borrow().enabled {
            if count == 0 {
                return (0, 0);
            }
            let total = self.visual_rows_total();
            let first_raw = (self.scroll_top.floor() as i64).max(0) as u32;
            let first = first_raw.min(total.saturating_sub(1));
            let rows = (self.viewport_h / self.line_height()).ceil() as u32 + 1;
            let last = first.saturating_add(rows).min(total.saturating_sub(1));
            return (self.locate_visual(first).0, self.locate_visual(last).0);
        }
        let first = (self.scroll_top.floor() as i64).max(0) as usize;
        let rows = (self.viewport_h / self.line_height()).ceil() as usize + 1;
        let last = (first + rows).min(count.saturating_sub(1));
        (first, last)
    }

    /// 第 `line` 行的可见长度（不含换行符）。
    pub fn line_display_len(&self, line: usize) -> usize {
        // 名字是历史遗留：这里一直返回**字符数**、不是显示列宽（第 180 轮就
        // 记过一次"名字过度声称"，别按名字改语义）。P284 起改为走 rope 的行末
        // 判定：绘制路径每个可见行每帧要问 5~6 次这个数，原先每次都从行首数到
        // 行尾并顺手物化整行——20 行 × 2 万字符的文档就是每帧两百万步整行扫描。
        // 口径与 `line_text(line).chars().count()` 逐字符等价（用例对拍钉住）。
        self.doc.line_body_len_chars(line)
    }

    /// 第 `line` 行「行首空白之后」的第一个非空白字符列（P311 智能 Home 的
    /// 高档落点）。整行皆空白（或空行）⇒ `None`：这种行没有缩进可去，
    /// 两档落点必须重合到行首，否则按 Home 会往**右**跑。
    /// 走 `chars_from` 惰性取字符：`Home` 可能被连按，不整行物化。
    pub(crate) fn first_non_blank_col(&self, line: usize) -> Option<usize> {
        let start = self.doc.line_to_char(line);
        let body = self.line_display_len(line);
        for (i, c) in self.doc.chars_from(start).take(body).enumerate() {
            if c != ' ' && c != '\t' {
                return Some(i);
            }
        }
        None
    }

    /// 软换行开关（设置项 word_wrap 下发）。
    pub fn wrap_enabled(&self) -> bool {
        self.wrap.borrow().enabled
    }

    /// 设置软换行开关（应用层 Settings 下发，fresh_tab 幂等）。
    /// 开启瞬间：清列块（设计 §4.10 互斥）、锁水平滚动为 0、整表重置；
    /// 关闭瞬间：清竖向目标列（goal 只在开态有意义）。
    pub fn set_word_wrap(&mut self, enabled: bool) {
        if enabled == self.wrap.borrow().enabled {
            return;
        }
        if enabled {
            self.clear_block();
            // B10：折行开态多光标互斥（设计 §4 #7）——附加光标随块一并折叠
            self.collapse_multi();
            self.scroll_left = 0.0;
            let (lines, cols) = (self.doc.line_count(), self.wrap_max_cols());
            let px = self.wrap_max_px();
            self.wrap
                .borrow_mut()
                .enable(lines, cols, px, self.tab_width);
            // ⑤（第 183 轮）：`enable` 即整表重置，对账由本函数末尾那次
            // `clamp_scroll` 的分摊步补齐（几何/开关/编辑三条路径共用同一收敛点）
        } else {
            self.wrap.borrow_mut().disable();
            self.goal_px = None;
        }
        self.clamp_scroll();
    }

    /// P99：设定折行预算是否预留垂直滚动条可视带宽。判定 = 垂直滚动条
    /// needed（内容超出视口），由控件层 draw 每帧按当前行程测量注入。
    ///
    /// 稳定性（无逐帧翻转）：折行段宽预算收缩只会**增加**（不会减少）
    /// 视觉行数——判定「需要滚动条」时预留，预留后行数更多、滚动条仍
    /// needed，状态自持；判定「放得下」时取消预留，取消后行数更少、
    /// 依然放得下，同样自持。两个方向各自自洽，仅内容/视口跨越边界
    /// 时切换一次。
    ///
    /// 预算变化经 [`Self::wrap_max_px`] 反映到 WrapCache 同步键 → 整表
    /// 重置 → 可见行经 draw 惰性收敛（v1 已披露的收敛模型），切换帧
    /// 内渲染以新预算排布，滚动范围下一帧对齐。
    pub fn set_wrap_sb_reserve(&mut self, reserve: bool) {
        self.wrap_sb_reserve = reserve;
    }

    /// 竖直滚动条几何的**唯一算式**：绘制、按下命中、悬停点亮、拖拽反解、
    /// 光标形状五处必须拿到同一份 `needed` 与同一份几何。
    ///
    /// 为什么要收成一份：改前只有 `draw` 那处接了 P116 滞回的
    /// `with_forced_needed`，另四处各自 `VScrollbar::measure` 算一份 ⇒
    /// 内容压在 ±2 行死区内（`wrap_sb_reserve` 还开着、条照旧画得出来）时
    /// `hits()` 因 `needed == false` 判不中，**一根看得见的滚动条点不动**，
    /// 按下落到正文去改选区、光标形状也给成文本 I 型；而抓握建立之后内容才
    /// 缩进死区那一档更糟——拿到的退化几何是 `thumb_h = 0`、`range_lines = 0`，
    /// `scroll_for_thumb_y` 恒返回 0 ⇒ 拖到一半视图跳回文档顶。P272 ⑦ 补的是
    /// 绘制侧的几何，交互侧那四份一直没跟着改（"分叉只守一边"那一族）。
    pub(crate) fn vscrollbar(&self, widget_h: f32) -> VScrollbar {
        let lh = self.line_height();
        let sb = VScrollbar::measure(
            self.scroll_content_lines(),
            self.viewport_h,
            lh,
            widget_h,
            self.scroll_top,
        );
        if !self.wrap_enabled() {
            return sb;
        }
        sb.with_forced_needed(wrap_sb_reserve_needed(
            self.scroll_content_lines() as f32,
            self.viewport_h / lh.max(1e-3),
            self.wrap_sb_reserve,
            WRAP_SB_RESERVE_HYSTERESIS_LINES,
        ))
    }

    /// 软换行可用显示列预算 = 折行预算 ÷ 列宽，≥1。
    /// P96 起仅作**列模型回退**用（真实字形布局未注入时，见
    /// `Self::wrap_line_breaks`）；有真实布局时按
    /// [`Self::wrap_max_px`] 像素断行。
    pub(crate) fn wrap_max_cols(&self) -> usize {
        let cw = self.char_width().max(0.1);
        let w = self.wrap_budget_px();
        (w / cw).floor().max(1.0) as usize
    }

    /// 软换行段宽像素预算 = 折行预算（来源见 [`Self::wrap_budget_px`]）。
    pub(crate) fn wrap_max_px(&self) -> f32 {
        self.wrap_budget_px()
    }

    /// 折行预算（像素，列模型与像素断行的单一来源）。
    ///
    /// P95：开态**不预留水平滚动条槽位**——hscroll 在软换行下恒隐藏
    /// （HScrollbar needed=false），预留的 SCROLLBAR_ZONE_W+2 会让折行
    /// 文本在窗口右缘留下一片可见空白（贴边留白观感）。
    ///
    /// P99：**垂直**滚动条需要出现（内容超出视口）时按
    /// [`VERTICAL_SCROLLBAR_RESERVE`] 让位——折行文本在滑块左侧收尾，
    /// 行尾字符不再被盖住/显得截断；内容放得下（无滚动条）时零预留
    /// 全宽贴边（P95 口径保留）。判定与稳定性见
    /// [`Self::set_wrap_sb_reserve`]。
    ///
    /// P115/P116：**行尾与文本区右缘恒留一个汉字宽**（= 默认字号全宽，
    /// [`RIGHT_EDGE_HAN_GAP`] 固定 16px）——英文半宽字符行尾不再贴右缘/
    /// 滚动条，组字挤出后文时右缘有余量缓冲；大字号下余量不随之膨胀
    /// （用户复报「放大后段变短、右侧空白大」）。折行断行（P96）与组字
    /// 重排（P115）共用本预算，口径单一。
    pub(crate) fn wrap_budget_px(&self) -> f32 {
        let full = (self.text_viewport_w() - RIGHT_EDGE_HAN_GAP).max(4.0);
        if self.wrap_sb_reserve {
            (full - VERTICAL_SCROLLBAR_RESERVE).max(4.0)
        } else {
            full
        }
    }

    /// 总视觉行数（开关关 = 逻辑行数；开 = Fenwick 段数前缀总和）。
    pub fn visual_rows_total(&self) -> u32 {
        if !self.wrap.borrow().enabled {
            return self.doc.line_count() as u32;
        }
        let mut w = self.wrap.borrow_mut();
        w.ensure_synced(
            self.doc.line_count(),
            self.wrap_max_cols(),
            self.wrap_max_px(),
            self.tab_width,
        );
        w.index.total()
    }

    /// P154：把整表软换行索引对账到当前文档（全量逐行 `segments_of_line`）。
    ///
    /// **为什么必须在本帧做**：行数变化（按回车/粘贴多行/删行）会让换行表
    /// 整表重置为「每行 1 段」，`visual_rows_total()` 因此在收敛前系统性
    /// 偏小；而 `ensure_visible` 的滚动夹紧与滚动条行程都在**绘制之前**取
    /// 该值算上限 → 视口被错误拉回上方，下一帧收敛后又跳回（用户复报：
    /// 末尾按回车「行号闪一下」，实测 scroll 24.9 → 2.9 → 25.9）。
    /// 由编辑汇点 [`Self::invalidate_highlight_from`] 在帧末调用；此时本帧
    /// 的夹紧已经发生（用的是旧上限，无害——夹紧是幂等钳制），对账后下一
    /// 帧一切读数都可信。
    ///
    /// 成本：逐行一次 `segments_of_line`。同代 memo 命中直接返回（不重算
    /// 断点、不 touch BIT），仅编辑点邻域重算；未命中的行才做真实字形断行。
    /// 只在「重置后尚未对账」时执行（`needs_reconcile`），稳态零开销。
    pub(crate) fn reconcile_wrap_index(&mut self) {
        if !self.wrap.borrow().enabled || !self.wrap.borrow().needs_reconcile() {
            return;
        }
        let lines = self.doc.line_count();
        for line in 0..lines {
            let text = self.line_text(line);
            self.segments_of_line(line, &text);
        }
        self.wrap.borrow_mut().mark_reconciled();
        // 游标与全量对账对齐：本预算下已全部收敛
        self.wrap_sweep_next = lines;
        self.wrap_sweep_px = self.wrap_max_px();
    }

    /// 测试钩子：⑤ 分摊对账的每次行数上限（用例据此造「一步收不完」的文档）。
    #[cfg(test)]
    pub(crate) fn wrap_reconcile_step(&self) -> usize {
        WRAP_RECONCILE_STEP
    }

    /// O-5 增量路径的收敛半边：只把**申报过**的第 `first..=last` 行喂进折行
    /// 索引（其余行由 `WrapIndex::shift_for_edit` 原样平移，内容没变 ⇒ 断点
    /// 仍可复用）。区间越界按文档尾部钳制——申报方给的是新文档坐标，
    /// 汇点之后不应越界，钳制只是防御。
    pub(crate) fn rebreak_wrap_lines(&mut self, first: usize, last: usize) {
        if !self.wrap.borrow().enabled {
            return;
        }
        let lines = self.doc.line_count();
        if lines == 0 {
            return;
        }
        let hi = last.min(lines - 1);
        for line in first.min(hi)..=hi {
            let text = self.line_text(line);
            self.segments_of_line(line, &text);
        }
    }

    /// 可信的真实字形布局：与正文**逐字符对齐**（字符数 + 1）**且字号与
    /// 当前一致**才返回。所有 [`WrapCache::segments_of`] 调用点必须经此
    /// 取 xs——换文档/换行内容的帧里 row_layouts 尚存上一帧布局，残缺 xs
    /// 会让像素断行在截断前缀上漏判溢出（boot 后 CJK 长行整行不折、滚动
    /// 不自愈）；P116：缩放帧旧字号 xs 长度对齐但字宽过期，同样不得
    /// 用于断行（否者 break 按旧字宽计算 → 缩小留白/放大超右缘）。
    /// B10：cursors.rs 的 caret_rect_at 重入也消费——pub(crate)。
    pub(crate) fn trusted_xs(&self, line: usize, body: &str) -> Option<&[f32]> {
        self.trusted_xs_len(line, body.chars().count())
    }

    /// [`Self::trusted_xs`] 的「已知字符数」入口——判据只有这一份，调用方已用
    /// O(1) 的 [`Self::line_display_len`] 量过长行时不必再为数一遍整行而扫它。
    pub(crate) fn trusted_xs_len(&self, line: usize, n_chars: usize) -> Option<&[f32]> {
        let size_ok = (self.row_layouts_font_size - self.font_size).abs() < 0.01;
        self.row_layouts
            .get(&line)
            .map(|v| &v[..])
            .filter(|xs| xs.len() == n_chars + 1 && size_ok)
    }

    /// (line, col) 的视觉行号（开关关 = line）。
    pub fn visual_row_of(&self, line: usize, col: usize) -> u32 {
        self.visual_row_and_next_seg(line, col).0
    }

    /// P297（第 206 轮 L-14）：与 [`Self::visual_row_of`] **同一份算式**，另外交出
    /// 「本行内下一个视觉段的起始列」——`None` 表示这一行再无新视觉行（关软换行、
    /// 已到最后一段、或行号越界）。
    ///
    /// 为什么要这一步：滚动条刻度按命中表整表换算，而第 200 段里的 50 条命中只产出
    /// **一颗**刻度。拿到"下一段的起点"就能用二分把同段的其余命中一次跳掉，不必逐条
    /// 问过（见 `EditorCore::scrollbar_hit_marks`）。算式只留一份，是为了不再造一次
    /// "刻度说的段序"与"绘制说的段序"两套口径（本仓已第 5 次）。
    pub(crate) fn visual_row_and_next_seg(&self, line: usize, col: usize) -> (u32, Option<usize>) {
        #[cfg(test)]
        self.visual_row_calls.set(self.visual_row_calls.get() + 1);
        if !self.wrap.borrow().enabled {
            return (line as u32, None);
        }
        let mut w = self.wrap.borrow_mut();
        w.ensure_synced(
            self.doc.line_count(),
            self.wrap_max_cols(),
            self.wrap_max_px(),
            self.tab_width,
        );
        let lines = self.doc.line_count();
        let line = line.min(lines);
        let prefix = w.index.prefix_rows(line);
        if line >= lines {
            return (prefix, None);
        }
        // P291：这里原先每次 `line_text` 物化整行、再数两遍字符数。滚动条刻度按
        // 命中表整表跑（一帧最多 `MARK_MAX_PER_KIND` 次）而那些行基本都不在视口
        // 内；断点有同代 memo，命中就不需要正文，字符数走 P284 的 O(1) 行末口径。
        let lens = self.line_display_len(line);
        let real_xs = self.trusted_xs_len(line, lens);
        let breaks = w.segments_of_lazy(line, real_xs, || self.line_text_ref(line));
        let seg = segment_index(&breaks, col, lens);
        let next_seg_col = breaks.get(seg + 1).copied();
        (prefix + seg as u32, next_seg_col)
    }

    /// 逻辑行 `line` 的视觉段数（测试诊断用）。
    #[cfg(test)]
    pub fn line_visual_segments(&self, line: usize) -> u32 {
        if !self.wrap.borrow().enabled {
            return 1;
        }
        let mut w = self.wrap.borrow_mut();
        w.ensure_synced(
            self.doc.line_count(),
            self.wrap_max_cols(),
            self.wrap_max_px(),
            self.tab_width,
        );
        let body = self.line_text(line);
        let real_xs = self.trusted_xs(line, &body);
        w.segments_of(line, &body, real_xs).len() as u32
    }

    /// 逻辑行 `line` 的段首列向量（调用方常已持有正文，免二次取串；
    /// 内部按需重算并差值更新 BIT）。
    ///
    /// xs 可信度见 [`Self::trusted_xs`]（历史：本处曾内联同款过滤，
    /// locate_visual 等其余调用点漏防——boot 后 CJK 长行整行不折）。
    pub(crate) fn segments_of_line(&self, line: usize, body: &str) -> Rc<Vec<usize>> {
        let mut w = self.wrap.borrow_mut();
        w.ensure_synced(
            self.doc.line_count(),
            self.wrap_max_cols(),
            self.wrap_max_px(),
            self.tab_width,
        );
        let real_xs = self.trusted_xs(line, body);
        w.segments_of(line, body, real_xs)
    }

    /// 视觉行反解：`(逻辑行, 段序, 段首列, 段末列)`。段末列 = 下一段
    /// 段首或行尾（含）。`visual` 越界钳到末行末段。
    /// 关态恒等退化：返回 `(visual, 0, 0, 行长)`。
    pub fn locate_visual(&self, visual: u32) -> (usize, usize, usize, usize) {
        let lines = self.doc.line_count();
        if !self.wrap.borrow().enabled {
            let line = (visual as usize).min(lines.saturating_sub(1));
            return (line, 0, 0, self.line_display_len(line));
        }
        if lines == 0 {
            return (0, 0, 0, 0);
        }
        let mut w = self.wrap.borrow_mut();
        w.ensure_synced(
            lines,
            self.wrap_max_cols(),
            self.wrap_max_px(),
            self.tab_width,
        );
        let total = w.index.total();
        let v = visual.min(total.saturating_sub(1));
        // 二分：最大 line 使 prefix_rows(line) ≤ v（prefix_rows = 该行
        // 首个视觉行号；行号 = 之前所有行的段数和——O(log n) 一次）
        let (mut lo, mut hi) = (0usize, lines);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if w.index.prefix_rows(mid) <= v {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let line = lo.saturating_sub(1);
        // P283 的整行 memo：本函数原先自己 `line_text()` 取串，而一帧里
        // `visible_range()` 要问它十几次（每次两问），长行文档就是每帧多抄
        // 十几遍整行。这里与正文／选区带／行布局共用同一份 `Rc<str>` 把手。
        let body = self.line_text_ref(line);
        let lens = body.chars().count();
        let real_xs = self.trusted_xs(line, &body);
        let breaks = w.segments_of(line, &body, real_xs);
        let off = (v.saturating_sub(w.index.prefix_rows(line))) as usize;
        let seg = off.min(breaks.len().saturating_sub(1));
        let seg_start = breaks[seg];
        let seg_end = breaks.get(seg + 1).copied().unwrap_or(lens);
        (line, seg, seg_start, seg_end)
    }

    /// 逻辑行 `line` 的首视觉行号（书签/行号/选区锚定用；O(log n)）。
    pub fn line_visual_base(&self, line: usize) -> u32 {
        if !self.wrap.borrow().enabled {
            return line as u32;
        }
        let mut w = self.wrap.borrow_mut();
        w.ensure_synced(
            self.doc.line_count(),
            self.wrap_max_cols(),
            self.wrap_max_px(),
            self.tab_width,
        );
        w.index.prefix_rows(line.min(self.doc.line_count()))
    }

    /// 滚动条/行程口径的「内容行数」（开态 = 视觉行数；关态 = 逻辑行数）。
    pub(crate) fn scroll_content_lines(&self) -> usize {
        if self.wrap.borrow().enabled {
            self.visual_rows_total() as usize
        } else {
            self.doc.line_count()
        }
    }

    /// 水平行程内容像素宽：软换行开态恒 0（hscroll 隐藏、needed=false）。
    pub(crate) fn hscroll_content_px(&self) -> f32 {
        if self.wrap.borrow().enabled {
            0.0
        } else {
            self.content_width_px()
        }
    }

    /// 清除竖向移动目标列（P37 打断口：任何非竖向操作调用）。
    pub(crate) fn clear_vertical_goal(&mut self) {
        self.goal_px = None;
    }

    /// 竖向移动的目标解析：目标视觉行内按 goal 像素列反解字符列。
    /// 返回 (line, col, visual)。视觉行越界（首行上/末行下）返回 None。
    pub(crate) fn vertical_target(
        &mut self,
        motion: Motion,
        page_rows: usize,
    ) -> Option<(usize, usize)> {
        let total = self.visual_rows_total();
        let cur_v = self.visual_row_of(self.cursor.line, self.cursor.col);
        let step: i64 = match motion {
            Motion::Up => -1,
            Motion::Down => 1,
            Motion::PageUp => -(page_rows.max(1) as i64),
            Motion::PageDown => page_rows.max(1) as i64,
            _ => return None,
        };
        let target_v = (cur_v as i64 + step).clamp(0, total as i64 - 1) as u32;
        if target_v == cur_v {
            return None;
        }
        // goal-column：竖向序列首步记录当前光标 x，序列内沿用
        if self.goal_px.is_none() {
            // P452：与光标几何同口径——整行走同帧 memo、字符数走 O(1) 行末判定，
            // 不再 `line_text()` + `px_of()`（后者内部还要再数一遍整行）。
            let lens = self.line_display_len(self.cursor.line);
            let text = self.line_text_ref(self.cursor.line);
            let col = self.cursor.col.min(lens);
            self.goal_px = Some(self.px_of_len(self.cursor.line, &text, col, lens));
        }
        let goal = self.goal_px.unwrap_or(0.0);
        let (line, _seg, s0, s1) = self.locate_visual(target_v);
        let lens = self.line_display_len(line);
        let text = self.line_text_ref(line);
        let (s0, s1) = (s0.min(lens), s1.min(lens));
        // 段相对 goal：续行从文本区左缘起排——goaI 换算为「段起点之后
        // 的像素偏移」再按字符中点反解（与 hit_test 同口径）
        let seg_base_px = self.px_of_len(line, &text, s0, lens);
        let goal_seg = goal - seg_base_px;
        let xs_fresh: Option<&[f32]> = self
            .row_layouts
            .get(&line)
            .map(|v| &v[..])
            .filter(|xs| xs.len().saturating_sub(1) >= lens);
        let mut col = if goal_seg <= 0.0 {
            s0 // goal 在段起点左侧 → 段首
        } else if let Some(xs) = xs_fresh {
            let mut c = s1; // 未命中（goal 越过段尾）→ 段尾
            for k in s0..s1 {
                let mid = (xs[k] + xs[k + 1]) * 0.5 - seg_base_px;
                if mid > goal_seg {
                    c = k;
                    break;
                }
            }
            c
        } else {
            // 列模型回退（无布局注入/布局滞后；绝对列累计——Tab 宽度
            // 依赖绝对列——再换算段相对）
            let mut acc = 0.0f32; // 绝对列
            let mut base = 0.0f32; // s0 之前的列数
            let mut c = s1;
            for (k, ch) in text.chars().enumerate() {
                if k >= s1 {
                    break;
                }
                let w = char_cols_with_width(ch, acc as usize, self.tab_width);
                if k < s0 {
                    base += w;
                } else {
                    let mid_rel = (acc + w * 0.5) * self.char_width() - base * self.char_width();
                    if mid_rel > goal_seg {
                        c = k;
                        break;
                    }
                }
                acc += w;
            }
            c
        };
        // 越段钳制：goaI 超出段尾 → 停在段末字符格（不跳到下一视觉段，
        // 光标视觉行保持目标行；末段（s1 == lens）允许到行尾）
        if col >= s1 && s1 < lens {
            col = s1.saturating_sub(1);
        }
        Some((line, col))
    }

    /// 在一张字形起点表里按**字符中点**反解列号：返回第一个「中点越过 `rel`」的
    /// 字符下标；都不越过则表尾。整行表与前缀表共用这一份算式——中点口径
    /// 只许有一份（P45 定「字符边界 = 真实 x 中点」，与列模型的左半/右半一致）。
    fn col_at_midpoint(xs: &[f32], rel: f32) -> usize {
        for (k, pair) in xs.windows(2).enumerate() {
            if rel < (pair[0] + pair[1]) * 0.5 {
                return k;
            }
        }
        xs.len().saturating_sub(1)
    }

    /// 命中测试：控件内坐标 -> 光标位置（CJK 双宽感知）。
    /// P13：x 需先减去水平滚动偏移——点击坐标在视口系，字符列在文档系。
    pub fn hit_test(&self, x: f32, y: f32) -> CursorPos {
        let gutter = self.gutter_width();
        let char_w = self.char_width();
        // 第 73 轮 ⑯：折行开态——y 先反解视觉行，再映射 (逻辑行, 段)，
        // x 命中落在该段字符区间内（段起点与绘制同源 px_of）
        if self.wrap.borrow().enabled {
            let total = self.visual_rows_total();
            if total == 0 {
                return CursorPos::default();
            }
            let v_f = self.scroll_top + (y.max(0.0) / self.line_height());
            let v = ((v_f.floor() as i64).clamp(0, total as i64 - 1)) as u32;
            let (line, _seg, s0, s1) = self.locate_visual(v);
            let text = self.line_text(line);
            let lens = text.chars().count();
            let (s0, s1) = (s0.min(lens), s1.min(lens));
            // 段相对 x：续行从文本区**左缘**起排（P94 左缘模型）——点击
            // 偏移（x−gutter）即段内偏移，**不得**再减 px_of(seg_start)：
            // 那会把注入布局的真实 x（如 xs[34]=952px）当段起点，所有
            // 续行点击全部落回段首（P96 像素测试当场暴露的潜伏 bug，
            // P94 测试全走列模型回退路径所以未被抓到）
            let rel = (x - gutter + self.scroll_left).max(0.0);
            let col = self.hit_col_in_range(line, &text, s0, s1, rel);
            return CursorPos { line, col };
        }
        let line_f = self.scroll_top + (y.max(0.0) / self.line_height());
        let line = ((line_f.floor() as i64).clamp(0, self.doc.line_count() as i64 - 1)) as usize;
        let text = self.line_text(line);
        let rel = (x - gutter + self.scroll_left).max(0.0);

        // P45：真实字形布局命中（与绘制同源，字符边界 = 真实 x 中点，
        // 与列模型的「左半/右半」选位语义一致）；布局滞后（注入的是
        // 上一帧旧文本，长度覆盖不到当前文本）整体回退列模型实时计算
        if let Some(xs) = self.row_layouts.get(&line) {
            let lens = text.chars().count();
            if xs.len().saturating_sub(1) >= lens {
                // 反向守卫：布局比**当前**文本长（行刚被改短、本帧还没重注入）
                // 时，中点反解可以把 col 推到旧行长度上去——钳回当前行长，
                // 越界列喂给 insert_str/backspace 就是 ropey 越界
                return CursorPos {
                    line,
                    col: Self::col_at_midpoint(xs, rel).min(lens),
                };
            } else if self.row_layouts_epoch == self.content_epoch
                && rel < xs.last().copied().unwrap_or(f32::MIN)
            {
                // P443：这张表是**本帧真注入的前缀**（超长行只 shape 覆盖视口
                // 那一段），而点击落在覆盖范围内 ⇒ 仍按真实字形中点判位，与上面
                // 整行表共用同一份算式。覆盖不到的列本来就在视口外。
                // 纪元不符＝刚打过字、这张表还是上一帧那版的头一段——那种帧
                // 一律走下面的列模型，与改前逐字同口径。
                let col = Self::col_at_midpoint(xs, rel);
                return CursorPos { line, col };
            }
        }

        let mut col = text.chars().count();
        let mut acc = 0.0f32; // 累计显示列（含 Tab 制表位推进）
        for (i, ch) in text.chars().enumerate() {
            let w = char_cols_with_width(ch, acc as usize, self.tab_width);
            // 落在字符左半边选前位，右半边选后位
            if rel < (acc + w * 0.5) * char_w {
                col = i;
                break;
            }
            acc += w;
        }
        CursorPos { line, col }
    }

    /// 折行开态：在段字符区间 `[s0, s1)` 内按**段相对** x（已扣 gutter/
    /// 水平偏移与段起点像素）反解字符列。真实布局新鲜走字形中点；
    /// 滞后回退列模型（段内累计从零起步）。
    pub(crate) fn hit_col_in_range(
        &self,
        line: usize,
        text: &str,
        s0: usize,
        s1: usize,
        rel: f32,
    ) -> usize {
        let char_w = self.char_width();
        let lens = text.chars().count();
        if s1 <= s0 {
            return s0;
        }
        if let Some(xs) = self.row_layouts.get(&line) {
            if xs.len().saturating_sub(1) >= lens {
                let base = xs[s0];
                for k in s0..s1 {
                    let mid = (xs[k] + xs[k + 1]) * 0.5 - base;
                    if rel < mid {
                        return k;
                    }
                }
                return Self::segment_tail_col(s1, lens);
            }
        }
        let mut acc = 0.0f32; // 绝对列累计（Tab 宽度依赖绝对列，不能段内重算）
        let mut base = 0.0f32; // s0 之前的列数（段起点）
        for (i, ch) in text.chars().enumerate() {
            if i >= s1 {
                break;
            }
            let w = char_cols_with_width(ch, acc as usize, self.tab_width);
            if i < s0 {
                base += w;
            } else {
                let mid_rel = (acc + w * 0.5) * char_w - base * char_w;
                if rel < mid_rel {
                    return i;
                }
            }
            acc += w;
        }
        Self::segment_tail_col(s1, lens)
    }

    /// 段尾列：**非末段**停在段内最后一格，末段才允许到行尾。
    ///
    /// 列 `s1` 同时是「本段之后」与「下一段之前」——返回它，`segment_index`
    /// 会把光标画到下一视觉行。点击段尾右侧的空白区时那等于光标凭空跳一行；
    /// 与竖向移动 [`Self::vertical_target`] 的段尾钳制同一条裁决。
    fn segment_tail_col(s1: usize, lens: usize) -> usize {
        if s1 < lens {
            s1.saturating_sub(1)
        } else {
            s1
        }
    }

    /// 第 `line` 行的不含换行文本，走**纪元键控 memo**（P283）。
    ///
    /// 为什么要有这条：一帧里同一个可见行会被正文、选区带、不可见字符标记、
    /// 链接下划线等好几个圈各取一次整行串——实测 14 个可见行取 47 次 ⇒ 同一行
    /// 被完整物化 3.4 遍。短行无所谓；而本仓的主用例（单行日志 / 压缩文件 /
    /// 长 CSV）里一行能有几万字符，那就是每帧多抄几百 KB 的堆分配 + memcpy。
    /// 本函数只有第一个调用方真的取串，同纪元内的后续调用方只多拿一个
    /// `Rc<str>` 把手（refcount +1）。
    ///
    /// 新鲜度与行布局 memo 同一底座：`content_epoch` 由
    /// `invalidate_highlight_from`（正文突变的唯一汇点）自增，纪元一变整表清空
    /// ⇒ 不存在"改完还发旧文本"的窗口。缓存按**字节**封顶，越过封顶**腾地方**
    /// （P293：逐出窗口外的条目；P292 之前是拒绝入表，那会让长行文档滚动后
    /// 每个消费者各抄一遍整行、且到下一次编辑前都不自愈）。
    /// 取串本身仍走 [`Self::line_text`]——两处口径（trim 掉行尾 `\n`/`\r`）
    /// 必须只有一份实现。
    pub(crate) fn line_text_ref(&self, line: usize) -> Rc<str> {
        // P292：额度按"本帧要画的行"给，不按一条拍脑袋的小数给。原值 256 KB 是
        // 按短行夹具定的，而本仓的主用例（单行日志 / 压缩文件 / 长 CSV）一行就
        // 能有几万字符——14 个可见行 × 20000 字符＝280 KB 已经越过旧额度，越过之后
        // 的策略是**拒绝入表**，于是同一行又被正文/选区/行布局各抄一遍，P283 那条
        // "每行一帧只物化一次"在长行下静默失效（实测：短行 17 次 / 20k 字符 21 次 /
        // 60k 字符 39 次，后者已退回 P283 改前的 47 次量级）。
        // 2 MB 是这个夹具的上一档量级（约 34 行 × 60000 字符），且它仍是**硬上限**：
        // 每个页签一份、随内容纪元清空，与文档总大小无关。
        const LINE_TEXT_MEMO_MAX_BYTES: usize = 2 * 1024 * 1024;
        let epoch = self.content_epoch;
        {
            let mut memo = self.line_text_memo.borrow_mut();
            if memo.epoch != epoch {
                memo.map.clear();
                memo.bytes = 0;
                memo.epoch = epoch;
            } else if let Some(hit) = memo.map.get(&line) {
                return hit.clone();
            }
        }
        let fetched: Rc<str> = Rc::from(self.line_text(line).as_str());
        let mut memo = self.line_text_memo.borrow_mut();
        // 只在仍是同一纪元时收表；顺手也挡住"缓存自己被写坏"的情况。
        if memo.epoch != epoch {
            return fetched;
        }
        // P293：额度满了逐出"本帧窗口之外"的条目，而不是拒绝新行入表。第 200 轮实测
        // 过旧策略的代价：同一份 20000 字符/行的文档连续滚 16 屏（全程不编辑 ⇒ 表不
        // 整表清空），前 7 屏每屏 14 次取串、第 8 屏 22、此后**恒 28**——先来的行占满
        // 额度，后到的屏每个消费者各抄一遍整行，而且不到下一次编辑绝不会自愈。
        // 窗口之内的是这帧正要共享的行，动它们等于把刚省的又抄回来；窗口之外的
        // （已经滚过去的、或整表扫来的）才是该丢的。
        if memo.bytes + fetched.len() > LINE_TEXT_MEMO_MAX_BYTES {
            let (lo, hi) = self.memo_evict_window();
            // 一次把窗口外的**都**扫走，而不是"刚腾出位置就停"：留着窗口外那些条目，
            // 下一次入表又要重扫整张表（短行长时间滚动时表能有几万条），那份扫描代价
            // 就会按表大小反复发生。窗口外的行按定义已离本帧 4 屏开外，丢了至多多取
            // 一次串。
            let far: Vec<usize> = memo
                .map
                .keys()
                .filter(|&&l| l < lo || l > hi)
                .copied()
                .collect();
            for l in far {
                if let Some(v) = memo.map.remove(&l) {
                    memo.bytes = memo.bytes.saturating_sub(v.len());
                }
            }
        }
        // 单行本身就有几 MB 时仍不收（这种行每次都现取，占着表反而把窗口内的挤掉）。
        if memo.bytes + fetched.len() <= LINE_TEXT_MEMO_MAX_BYTES {
            memo.bytes += fetched.len();
            memo.map.insert(line, fetched.clone());
        }
        fetched
    }

    /// [`Self::line_text_ref`] 逐出时保留的行区间：本帧可见区（`memo_window`，由
    /// `refresh_visible_row_layouts` 每帧刷新的快照）向两侧各外扩 `4 × 视口行数`，
    /// 让来回滚半屏不必重新取串。
    ///
    /// ⚠️ 这里**不能**现算 `visible_range()`：`visual_row_of` 的取正文闭包是在
    /// `self.wrap.borrow_mut()` 持锁期间调进 `line_text_ref` 的，而开态的
    /// `visible_range()` 内部要 `wrap.borrow_mut()` ⇒ 当场 `already borrowed` panic。
    /// 只读普通字段（`viewport_h` / `font_size`）才是安全的；窗口值读到陈旧也只是
    /// 缓存少留一会儿，不可能给出错文本（表按 `content_epoch` 失效）。
    fn memo_evict_window(&self) -> (usize, usize) {
        let lh = self.line_height();
        let rows = if lh > 0.0 {
            (self.viewport_h / lh).ceil() as usize + 1
        } else {
            1
        };
        let pad = rows * 4 + 8;
        let (first, last) = self.memo_window;
        (first.saturating_sub(pad), last + pad)
    }

    /// 第 `line` 行的不含换行文本。
    pub(crate) fn line_text(&self, line: usize) -> String {
        if line >= self.doc.line_count() {
            return String::new();
        }
        #[cfg(test)]
        self.line_text_calls.set(self.line_text_calls.get() + 1);
        // 剥行尾走 core 那份唯一实现（`trim_line_breaks`）：原先本地写的是
        // `trim_end_matches(['\n','\r'])`，它与 `line_body_len_chars` 曾有同一个
        // 盲区（漏掉 VT/FF/NEL/LS/PS），于是"正文长度"与"正文文本"两套口径
        // 各走一半（第 242 轮定案 R-11）。
        editpad_core::trim_line_breaks(&self.doc.line_str(line)).to_owned()
    }

    /// 测试钩子（O-1）：读取并清零 `line_text` 取串计数。用法 = 绘制前清零、
    /// 绘制后取值，断言的是**次数上界**而非耗时，故与机器负载无关。
    #[cfg(test)]
    pub(crate) fn take_line_text_calls(&self) -> usize {
        self.line_text_calls.take()
    }

    /// 测试钩子（第 206 轮 L-14）：读取并清零 `visual_row_of` 的调用次数。
    #[cfg(test)]
    pub(crate) fn take_visual_row_calls(&self) -> usize {
        self.visual_row_calls.take()
    }

    /// 第 `line` 行行首缩进的显示列数（缩进参考线定位）。
    ///
    /// P278：与 [`Self::line_text`] 不是一条路——本查询只吃行首那几个字符。
    /// 参考线每个可见行都要问一次「这行缩进几列」，旧写法为此把整行物化成
    /// String：单行日志/压缩文件这类主用例里等于每帧白抄几千到几万字符，
    /// 而绝大多数答案就是 0。字符流经 `leading_indent_cols_of` 在首个非空白
    /// （含换行）处终止，故与整行口径逐字符一致。
    pub(crate) fn line_leading_indent_cols(&self, line: usize) -> usize {
        if line >= self.doc.line_count() {
            return 0;
        }
        let start = self.doc.line_to_char(line);
        leading_indent_cols_of_with_width(self.doc.chars_from(start), self.tab_width)
    }

    /// 行号栏宽度。
    ///
    /// P59：系数 0.7→1.0——行号以正文字号×1.0 渲染，数字宽 = char_w，
    /// 旧系数让右对齐的行号盒比数字窄 ~30%，右对齐向左溢出画出控件左缘
    /// （iced 文本裁剪对 Cached 文本不生效，无法兜底）。盒宽 ≥ 数字宽后
    /// 溢出消失；GUTTER_MIN 继续充当行号与正文的间距。
    /// 第 60 轮：左侧加 BOOKMARK_STRIP 书签条带（圆点槽位），行号右缘
    /// 相对条带右缘的位置不变——所有消费方都经本函数取宽，无硬编码。
    pub fn gutter_width(&self) -> f32 {
        let digits = self.doc.line_count().to_string().len().max(3);
        BOOKMARK_STRIP + GUTTER_MIN + digits as f32 * self.char_width()
    }

    /// 心跳：翻转闪烁相位（由应用层节拍驱动）。P53：按真实流逝间隔门控
    /// ——淡出动画期间心跳临时加密到 33ms 快拍，相位翻转仍保持
    /// ~CARET_BLINK_MS 节奏，光标闪烁不受动画驱动影响。
    pub fn tick_blink(&mut self) {
        self.tick_blink_at(std::time::Instant::now());
    }

    /// 减少动画：开启后光标常显、滚动条常显且不淡出；退出时给光标与
    /// 滚动条一个完整活动窗，避免刚恢复动效就立刻进入隐藏相位。
    pub fn set_reduce_motion(&mut self, enabled: bool) {
        if self.reduce_motion == enabled {
            return;
        }
        self.reduce_motion = enabled;
        self.blink_on = true;
        self.last_blink_at = None;
        if !enabled {
            self.last_activity = Some(std::time::Instant::now());
            self.sb_activity = Some(std::time::Instant::now());
        }
    }

    /// 组字（IME 预编辑）是否进行中——preedit 非空即算。
    ///
    /// P167（应用光标组字期恒不绘制）与 P279（闪烁拍可否省掉）共用本判据，
    /// 两处不可能各说一套。
    pub(crate) fn preedit_active(&self) -> bool {
        self.preedit.as_deref().is_some_and(|p| !p.is_empty())
    }

    /// P279：这一拍闪烁心跳**有没有可能改变画面**——应用层据此决定还订不订
    /// 这条订阅。
    ///
    /// 在 P117 之后（vendor 恒整视口栅格化、部分损伤呈现被禁用）一条消息就是
    /// 一整帧，所以"每 530ms 翻一次一个没人看的相位"是真金白银的白绘。组字
    /// 进行中应用光标根本不绘制（P167），相位翻与不翻像素逐帧相同；而这条链
    /// 还兼着竖直滚动条淡出的快拍驱动，故淡出进行中必须留拍——两个条件合成
    /// 本判据，组字期一结束（提交/取消都是一条消息，`subscription` 随即重键）
    /// 闪烁就恢复。IME 候选窗定位走 `ime_anchor_rect`，与本拍无关，不受影响。
    pub fn blink_tick_needed(&self) -> bool {
        self.blink_tick_needed_at(std::time::Instant::now())
    }

    /// [`Self::blink_tick_needed`] 的可注入时钟版（单测用，同 `scrollbar_fading_at`）。
    pub(crate) fn blink_tick_needed_at(&self, now: std::time::Instant) -> bool {
        if self.reduce_motion {
            return false;
        }
        self.scrollbar_fading_at(now) || !self.preedit_active()
    }

    /// [`Self::tick_blink`] 的可注入时钟版（单测用）。
    pub(crate) fn tick_blink_at(&mut self, now: std::time::Instant) {
        if self.reduce_motion {
            self.blink_on = true;
            self.last_blink_at = Some(now);
            return;
        }
        let blink_due = self
            .last_blink_at
            .is_none_or(|t| now.duration_since(t).as_millis() >= CARET_BLINK_MS as u128);
        if blink_due {
            if self
                .last_activity
                .is_none_or(|t| now.duration_since(t).as_millis() >= CARET_ACTIVE_MS)
            {
                self.blink_on = !self.blink_on;
            }
            self.last_blink_at = Some(now);
        }
    }

    /// 光标活动（移动/输入/点击）：立即常显并重置活动时刻。
    pub fn poke_caret(&mut self) {
        self.blink_on = true;
        self.last_activity = Some(std::time::Instant::now());
    }

    /// 此刻是否应绘制光标：活动窗口期内常显，静止期按相位隐现。
    /// P167：组字进行中恒隐藏——组字串自带插入点指示（下划线 + 组字
    /// 光标），应用光标叠画在组字尾且随闪烁相位忽隐忽现，同类编辑器
    /// 与字处理软件组字期均不显示文本光标（用户对照截图复报
    /// 「光标不对」）。IME 定位（request_input_method 的 caret
    /// rect）不经本闸，候选窗跟随不受影响。
    pub fn caret_visible(&self) -> bool {
        if self.preedit_active() {
            return false;
        }
        if self.reduce_motion {
            return true;
        }
        if let Some(t) = self.last_activity {
            if t.elapsed().as_millis() < CARET_ACTIVE_MS {
                return true;
            }
        }
        self.blink_on
    }

    /// 滚动/滚动条交互活动：重置竖直滚动条显示计时（淡出中的条立即回全显）。
    pub fn touch_scrollbar_activity(&mut self) {
        self.sb_activity = Some(std::time::Instant::now());
    }

    /// 当前竖直滚动条绘制 alpha（0 = 隐藏，1 = 全显）。
    pub fn scrollbar_visibility(&self) -> f32 {
        self.scrollbar_visibility_at(std::time::Instant::now())
    }

    /// [`Self::scrollbar_visibility`] 的可注入时钟版（单测用）。
    pub(crate) fn scrollbar_visibility_at(&self, now: std::time::Instant) -> f32 {
        if self.reduce_motion {
            return 1.0;
        }
        match self.sb_activity {
            None => 0.0,
            Some(t) => scrollbar_alpha(now.duration_since(t).as_millis() as u32),
        }
    }

    /// 淡出动画是否进行中（应用层 CaretTick 常驻链据此切换 33ms 快拍）。
    pub fn scrollbar_fading(&self) -> bool {
        self.scrollbar_fading_at(std::time::Instant::now())
    }

    pub(crate) fn scrollbar_fading_at(&self, now: std::time::Instant) -> bool {
        if self.reduce_motion {
            return false;
        }
        match self.sb_activity {
            None => false,
            Some(t) => {
                let e = now.duration_since(t).as_millis() as u32;
                e > SCROLLBAR_IDLE_MS && e < SCROLLBAR_IDLE_MS + SCROLLBAR_FADE_MS
            }
        }
    }

    /// P115：组字串在光标处的**可显示宽**（px）——软换行开态钳到
    /// 「折行预算 − 段内起点」（段末字符右缘 ≤ 预算不贴满，P96；空行/
    /// 段尾按整段预算计——修前用段末字符右缘作段尾，空行段 [0,0)
    /// 剩余被算成 0 → 空行/行尾组字整条消失）；关态 = 原宽。
    /// `w` = 组字串实测宽（调用方量度）。供组字占位（后文右移/C 段
    /// 起点）与光标/下划线偏移共用同一口径。
    pub(crate) fn preedit_visual_w(&self, col: usize, w: f32) -> f32 {
        if !self.wrap.borrow().enabled {
            return w;
        }
        let line = self.cursor.line;
        let lens = self.line_display_len(line);
        let text = self.line_text_ref(line);
        let col = col.min(lens);
        let breaks = self.segments_of_line(line, &text);
        let seg = segment_index(&breaks, col, lens);
        let seg_start = breaks[seg];
        let rel =
            self.px_of_len(line, &text, col, lens) - self.px_of_len(line, &text, seg_start, lens);
        let remain = (self.wrap_max_px() - rel).max(0.0);
        w.min(remain)
    }

    /// 相对控件的光标矩形（供输入法定位候选框，双宽感知）。
    /// P13：x 含水平滚动偏移的抵扣——返回值是视口系坐标。
    /// 第 73 轮 ⑯：软换行开态 y 走视觉行映射（光标所在段），x 走**段
    /// 相对**定位（续行从文本区左缘起排，主流折行口径）。
    /// B10：多光标绘制经 [`Self::caret_rect_at`] 提参重入，本函数保持
    /// 主光标语义不变。
    pub fn caret_rect_relative(&self) -> Rectangle {
        self.caret_rect_at(self.cursor)
    }

    /// ⑧（第 185 轮）：IME 候选框该用的矩形。组字中取**上一帧真正画出来的**那个
    /// 插入点（组字带右端，重排时随重排换段——见 `EditorCore::ime_anchor`），
    /// 非组字帧恒退回精确的提交态几何。
    pub fn ime_anchor_rect(&self) -> Rectangle {
        let caret = self.caret_rect_relative();
        match self.ime_anchor.get() {
            Some((x, y)) => Rectangle { x, y, ..caret },
            None => caret,
        }
    }

    pub fn set_viewport_height(&mut self, h: f32) {
        self.viewport_h = h.max(self.line_height());
        self.clamp_scroll();
        // P53：几何变化（窗口缩放/字号调整）后滚动条重新点亮
        self.touch_scrollbar_activity();
    }

    /// 同步视口宽度（P13；RedrawRequested 时与高度一起更新）。
    ///
    /// ⑤（第 183 轮）：宽度也走一次夹紧——它是折行像素预算的输入，改宽即
    /// 「整表重置」，[`Self::clamp_scroll`] 会在未对账的窗口里既不按虚低上限
    /// 钳制、又把收敛往前推一步（关态恒等地就是原来的钳制，零额外成本）。
    pub fn set_viewport_width(&mut self, w: f32) {
        self.viewport_w = w.max(0.0);
        self.clamp_scroll_horizontal();
        self.clamp_scroll();
    }

    /// ⑤：把「整表重置后未对账」的窗口往前推进 [`WRAP_RECONCILE_STEP`] 行。
    /// 返回 `true` = 全部行已按当前预算重算完（`total()` 自此可信）。
    ///
    /// 与编辑汇点用的全量 [`Self::reconcile_wrap_index`] 同一套逐行
    /// `segments_of_line`，只是分摊到多次调用；游标随预算漂移归零，
    /// 因为重置过的表里游标之前的行也已退回「每行 1 段」。
    fn reconcile_wrap_step(&mut self) -> bool {
        let px = self.wrap_max_px();
        let lines = self.doc.line_count();
        if (px - self.wrap_sweep_px).abs() > 0.5 || self.wrap_sweep_next > lines {
            self.wrap_sweep_px = px;
            self.wrap_sweep_next = 0;
        }
        let from = self.wrap_sweep_next.min(lines);
        let hi = (from + WRAP_RECONCILE_STEP).min(lines);
        for line in from..hi {
            let text = self.line_text(line);
            self.segments_of_line(line, &text);
        }
        self.wrap_sweep_next = hi;
        if hi < lines {
            return false;
        }
        self.wrap.borrow_mut().mark_reconciled();
        true
    }

    /// 视口高度（像素）。应用层暂未消费，供测试与后续里程碑（如状态栏显示）使用。
    #[allow(dead_code)]
    pub fn viewport_height(&self) -> f32 {
        self.viewport_h
    }

    /// 控件层专用的可见性保证入口。
    pub(crate) fn ensure_visible_pub(&mut self) {
        self.ensure_visible();
    }

    /// 鼠标按下决定焦点归属：落点在编辑区内 → 接管焦点；
    /// 落点在区外（查找框、工具栏……） → 交出焦点并清掉残留组字串。
    pub fn pointer_focus(&mut self, inside: bool) {
        self.focused = inside;
        if !inside {
            // 焦点离开时组字中断，内联预编辑串不能悬在正文里
            self.preedit = None;
            // P37：失焦打断打字组（去查找框搜一圈再回来，输入不该并组）
            self.break_typing();
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// 归一化选区（起点<=终点）；无锚点返回 None。
    pub fn ordered_selection(&self) -> Option<(CursorPos, CursorPos)> {
        let anchor = self.anchor?;
        if (anchor.line, anchor.col) <= (self.cursor.line, self.cursor.col) {
            Some((anchor, self.cursor))
        } else {
            Some((self.cursor, anchor))
        }
    }
}
