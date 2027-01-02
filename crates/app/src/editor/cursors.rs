//! B10 多光标一期（设计 docs/multi-cursor-design.md）：附加光标集的
//! 增删/排序去重/折叠与行内步进。Phase 2：同步编辑（InsertText/
//! Backspace/Delete 从后往前逐点应用、单快照）与添加下一匹配（Ctrl+M）。
//! 二期首批（roadmap §9 第 7 行）：选区按行拆分＝每行正文末尾各一条光标。

use super::*;

/// 鼠标在附加光标集上落下的粒度（B10 二期「选区镜像同步」）：
/// `Point` ＝ Alt+单击（只落光标，一期既有语义），`Word` ＝ Alt+双击
/// （连词带选区进集合），`Line` ＝ Alt+三击（整行正文，**不含行尾换行**）。
pub(crate) enum ExtraTap {
    Point,
    Word,
    Line,
}

impl EditorCore {
    /// 是否存在附加光标（空集 = 单光标恒等退化，全部新路径短路）。
    pub(crate) fn has_multi(&self) -> bool {
        !self.extra_cursors.is_empty()
    }

    /// 折叠为单光标。返回是否原本存在附加光标（调用方据此刷新）。
    pub(crate) fn collapse_multi(&mut self) -> bool {
        let had = self.has_multi();
        self.extra_cursors.clear();
        self.clear_vertical_goal();
        // P328：这里**不**清逐点组尾，不是漏——读它的唯一路径是本文件的 `multi_edit`，
        // 而它开头就 `if !self.has_multi() { return None }` 短路；集合空着时那份串
        // 无从被消费。日后重新造集合的三条手势（Alt+点击／Ctrl+M／拆行）都先经
        // `break_typing` 把它清掉 ⇒ 失效机制只留两处（汇点 ＋ 逐点偏移对齐），
        // 不在这儿再补一道"第二重保险"（本仓 R-5：两道保险互相顶班＝探针短路后全绿）。
        // 单光标那份组状态同样故意不动：折叠后的回退路径要继续用它成组。
        had
    }

    /// 维持「文档位序升序、同位去重（优先保留带选区者）」的不变量。
    /// 主光标位置不参与去重——附加光标落在主光标位即无意义，新增时拒。
    pub(crate) fn sort_dedup_cursors(&mut self) {
        self.extra_cursors
            .sort_by_key(|e| (e.cursor.line, e.cursor.col, e.anchor.is_none()));
        self.extra_cursors
            .dedup_by_key(|e| (e.cursor.line, e.cursor.col));
    }

    /// 多光标手势的结构性互斥（设计 §3.3/§4）：列块态（自带一套锚点语义）
    /// 与组字态（IME 只锚主光标）一律拒绝。四条生产者（Alt+点／Ctrl+M／
    /// 拆行／Alt+双击三击）共用这一份判据——曾经各抄一遍，而本仓的口径
    /// 分叉历来长在这种副本上。软换行开态自“软换行多光标”起不再拒绝：
    /// 光标位置仍是逻辑行列，视觉行几何只在导航/绘制时按各自光标换算。
    fn multi_gesture_blocked(&self) -> bool {
        self.block_sel.is_some() || self.preedit.is_some()
    }

    /// Alt+Click：点击处加/移除附加光标。守卫（设计 §3.3/§4）：列块态 /
    /// 组字态拒绝（软换行允许）；点击主光标位 = 无意义 no-op；命中
    /// 既有附加光标（同行列）= 移除；封顶拒新增。成功后打断组字组。
    /// 返回集合是否发生变化（调用方据此刷新）。
    pub(crate) fn toggle_extra_cursor(&mut self, at: CursorPos) -> bool {
        if self.multi_gesture_blocked() {
            return false;
        }
        if at == self.cursor {
            return false;
        }
        if let Some(i) = self.extra_cursors.iter().position(|e| e.cursor == at) {
            self.extra_cursors.remove(i);
            self.clear_vertical_goal();
            self.break_typing();
            return true;
        }
        if self.extra_cursors.len() >= MAX_EXTRA_CURSORS {
            return false;
        }
        self.extra_cursors.push(ExtraCursor {
            cursor: at,
            anchor: None,
        });
        self.clear_vertical_goal();
        self.sort_dedup_cursors();
        self.break_typing();
        true
    }

    /// B10 二期「选区镜像同步」：鼠标手势的统一入口。`Point` 走一期既有
    /// [`Self::toggle_extra_cursor`]（逐字不变）；`Word`/`Line` 把点击处
    /// 的范围连选区一起加进集合，于是附加光标第一次能持有选区带。
    /// 词口径复用 [`Self::word_range_at`]＝与不按 Alt 的双击同一个词，
    /// 两套口径会当场喂出两种手感。
    pub(crate) fn tap_extra_cursor(&mut self, at: CursorPos, tap: ExtraTap) -> bool {
        match tap {
            ExtraTap::Point => self.toggle_extra_cursor(at),
            ExtraTap::Word => match self.word_range_at(at) {
                Some((start, end)) => self.attach_extra_selection(start, end),
                None => false, // 空行/点处无字符：无从选词，静默 no-op
            },
            ExtraTap::Line => {
                let body = self.line_display_len(at.line);
                if body == 0 {
                    return false; // 空行没有正文可选
                }
                // 只取正文、故意不含行尾换行（既不像三击主选区那样
                // `line_end_plus_break`）：跨行选区会让 `multi_edit` 的
                // `range_crosses_lines` 把整批光标折叠掉，下一次打字
                // 看起来就是"多光标自己消失了"。
                let start = CursorPos {
                    line: at.line,
                    col: 0,
                };
                let end = CursorPos {
                    line: at.line,
                    col: body,
                };
                self.attach_extra_selection(start, end)
            }
        }
    }

    /// 把 `start..end`（同一逻辑行内、非零宽）作为一条带选区的附加光标
    /// 放进集合。返回集合是否变化；拒绝时一字未动（被拒的尝试全有或
    /// 全无，与 [`Self::split_selection_by_lines`] 同口径）。
    ///
    /// 次序就是设计本身，两步"清理"都不是可选的卫生活：
    /// [`Self::multi_edit`] 的干扰判据对「零宽点落在区间内部」与「同起点
    /// 一宽一零」都是**整批折叠**（`edits.windows(2)`），所以新选区落进来
    /// 时，被它吞掉的标点必须一起走——留着它们，用户下一次打字不是在这
    /// 几点插入，而是整个集合被清空。
    fn attach_extra_selection(&mut self, start: CursorPos, end: CursorPos) -> bool {
        if self.multi_gesture_blocked() {
            return false;
        }
        let Some((s, e)) = self.cursor_selection_offsets(Some(start), end) else {
            return false; // 零宽（空区间）不参与
        };
        let main_off = self.cursor_offset();
        if s < main_off && main_off < e {
            // 主光标落在新区间内部：它那个零宽插入点会被判成干扰
            return false;
        }
        if let Some(i) = self
            .extra_cursors
            .iter()
            .position(|ec| self.cursor_selection_offsets(ec.anchor, ec.cursor) == Some((s, e)))
        {
            // 同一段再点一次 = 取消（与点位移除那条同一手感）
            self.extra_cursors.remove(i);
            self.clear_vertical_goal();
            self.break_typing();
            return true;
        }
        // 与新区间相交的既有点一律让位。两类都要走：①带选区者真交叠
        // （贴边相邻不算）；②零宽点落在 `[s, e)` 内——压在被吞区间里＝
        // 「点在区间内部」，正好压在起点＝「同起点一宽一零」，`multi_edit`
        // 对这两类的处置都是**整批折叠**。留着它们的后果不是插错位置，
        // 是用户下一次打字整个集合被清空。贴右缘 `e` 的零宽点合法相邻，保留。
        let swallowed: Vec<usize> = self
            .extra_cursors
            .iter()
            .enumerate()
            .filter_map(|(i, ec)| {
                let hits = match self.cursor_selection_offsets(ec.anchor, ec.cursor) {
                    Some((os, oe)) => os < e && s < oe,
                    None => {
                        let point = self.doc.line_to_char(ec.cursor.line) + ec.cursor.col;
                        s <= point && point < e
                    }
                };
                hits.then_some(i)
            })
            .collect();
        for i in swallowed.iter().rev() {
            self.extra_cursors.remove(*i);
        }
        if self.extra_cursors.len() >= MAX_EXTRA_CURSORS {
            return false;
        }
        self.extra_cursors.push(ExtraCursor {
            cursor: end,
            anchor: Some(start),
        });
        self.clear_vertical_goal();
        self.sort_dedup_cursors();
        self.break_typing();
        true
    }

    /// 多光标完整键盘导航：每个光标（主 + 附加）在各自的目标列与选区
    /// 上跑同一套 `move_local` 语义，全部算完再按落点合并。导航不产快照、
    /// 不置脏；非扩展移动先塌掉该光标自己的选区，Shift 移动保留/建立锚点。
    ///
    /// 合并口径：同一落点只留一个。有选区者优先，跨度更长者优先，同长取
    /// 锚点靠前者；裸光标只在同落点都没有选区时留下。主光标所在组继续
    /// 承担主光标身份（视口、IME 锚点），其余组按文档位序成为附加光标。
    pub(crate) fn apply_multi_motion(&mut self, motion: Motion, extend: bool) {
        #[derive(Clone, Copy)]
        struct NavCursor {
            cursor: CursorPos,
            anchor: Option<CursorPos>,
            goal: Option<f32>,
            main: bool,
        }
        #[derive(Clone, Copy)]
        struct NavGroup {
            cursor: CursorPos,
            anchor: Option<CursorPos>,
            goal: Option<f32>,
            has_main: bool,
        }

        self.break_typing();
        self.clear_block();
        let mut nav = Vec::with_capacity(self.extra_cursors.len() + 1);
        nav.push(NavCursor {
            cursor: self.cursor,
            anchor: self.anchor,
            goal: self.goal_px,
            main: true,
        });
        for ec in &self.extra_cursors {
            nav.push(NavCursor {
                cursor: ec.cursor,
                anchor: ec.anchor,
                goal: self.extra_goals.get(&ec.cursor).copied(),
                main: false,
            });
        }
        for item in &mut nav {
            let anchor = if extend {
                item.anchor.or(Some(item.cursor))
            } else {
                None
            };
            self.cursor = item.cursor;
            self.anchor = anchor;
            self.goal_px = item.goal;
            self.move_local(motion);
            let anchor = if self.anchor == Some(self.cursor) {
                None
            } else {
                self.anchor
            };
            item.cursor = self.cursor;
            item.anchor = anchor;
            item.goal = self.goal_px;
        }
        nav.sort_by_key(|item| {
            (
                item.cursor.line,
                item.cursor.col,
                item.anchor.map(|a| (a.line, a.col)),
            )
        });
        let mut groups: Vec<NavGroup> = Vec::with_capacity(nav.len());
        for item in nav {
            if let Some(last) = groups.last_mut().filter(|g| g.cursor == item.cursor) {
                let cur_span = self
                    .cursor_selection_offsets(last.anchor, last.cursor)
                    .map(|(s, e)| e - s)
                    .unwrap_or(0);
                let new_span = self
                    .cursor_selection_offsets(item.anchor, item.cursor)
                    .map(|(s, e)| e - s)
                    .unwrap_or(0);
                let earlier_anchor = match (item.anchor, last.anchor) {
                    (Some(new), Some(old)) => (new.line, new.col) < (old.line, old.col),
                    _ => false,
                };
                let prefer_new =
                    new_span > cur_span || (new_span == cur_span && new_span > 0 && earlier_anchor);
                if prefer_new {
                    last.anchor = item.anchor;
                    last.goal = item.goal;
                }
                last.has_main |= item.main;
            } else {
                groups.push(NavGroup {
                    cursor: item.cursor,
                    anchor: item.anchor,
                    goal: item.goal,
                    has_main: item.main,
                });
            }
        }

        self.extra_cursors.clear();
        self.extra_goals.clear();
        let mut main_set = false;
        for group in groups {
            if group.has_main {
                self.cursor = group.cursor;
                self.anchor = group.anchor;
                self.goal_px = group.goal;
                main_set = true;
            } else {
                self.extra_cursors.push(ExtraCursor {
                    cursor: group.cursor,
                    anchor: group.anchor,
                });
                if let Some(goal) = group.goal {
                    self.extra_goals.insert(group.cursor, goal);
                }
            }
        }
        debug_assert!(main_set, "主光标始终在导航集合中，合并后必有主组");
        self.ensure_visible();
    }

    /// 多光标全集（主光标 + 附加）按文档位序——绘制层逐光标消费。
    pub(crate) fn all_cursors(&self) -> Vec<CursorPos> {
        let mut all: Vec<CursorPos> = self
            .extra_cursors
            .iter()
            .map(|e| e.cursor)
            .chain(std::iter::once(self.cursor))
            .collect();
        all.sort_by_key(|p| (p.line, p.col));
        all.dedup();
        all
    }

    /// 任意位置的光标矩形（主光标 `caret_rect_relative` 提参重入；
    /// 折行开态按该光标所在视觉段定位，绘制层逐光标消费）。
    pub(crate) fn caret_rect_at(&self, pos: CursorPos) -> Rectangle {
        // P450：光标几何改吃「同帧共享的整行 memo + O(1) 行末判定」。改前这里是
        // `line_text()`（整行物化一次）＋两遍 `chars().count()`（`px_of` 内部一
        // 遍、折行分支再一遍），而它**每帧每光标**都跑一次（`draw_carets`：主光标
        // 一次、每个附加光标各一次）⇒ 长行多光标时每帧白抄 N 份整行。
        // 护栏见 `caret_layer_shares_the_line_text_memo_across_cursors`。
        let lens = self.line_display_len(pos.line);
        let text = self.line_text_ref(pos.line);
        let col = pos.col.min(lens);
        // P45：滞后感知（同 ensure_visible_horizontal）——布局新鲜走真实
        // 字形位置，滞后回退列模型实时计算；IME 候选框定位同样受益
        let x_px = self.px_of_len(pos.line, &text, col, lens);
        let (v, seg_start) = if self.wrap.borrow().enabled {
            let mut w = self.wrap.borrow_mut();
            w.ensure_synced(
                self.doc.line_count(),
                self.wrap_max_cols(),
                self.wrap_max_px(),
                self.tab_width,
            );
            let real_xs = self.trusted_xs(pos.line, &text);
            let breaks = w.segments_of(pos.line, &text, real_xs);
            let seg = segment_index(&breaks, col, lens);
            let v = w.index.prefix_rows(pos.line) + seg as u32;
            (v, breaks[seg])
        } else {
            (pos.line as u32, 0)
        };
        Rectangle {
            x: self.gutter_width() + (x_px - self.px_of_len(pos.line, &text, seg_start, lens))
                - self.scroll_left,
            // P88：字形墨迹在行盒内下浮 ink_offset——光标矩形下移到
            // 墨迹顶对齐，高度同步收窄到墨迹盒（行盒顶对齐会让光标
            // 顶部悬在首行上方空带、底部压进下行间隙，见
            // measure_ink_box 注释；IME 候选框定位同样受益）
            y: (v as f32 - self.scroll_top) * self.line_height() + self.ink_offset,
            width: CARET_WIDTH,
            height: (self.line_height() - 2.0 * self.ink_offset).max(CARET_WIDTH * 2.0),
        }
    }

    /// 光标的非空选区字符偏移区间（无选区/零宽 = None）。主光标与附加
    /// 光标共用：附加光标的 anchor 语义与主 anchor 相同（anchor..cursor）。
    pub(crate) fn cursor_selection_offsets(
        &self,
        anchor: Option<CursorPos>,
        cursor: CursorPos,
    ) -> Option<(usize, usize)> {
        let a = anchor?;
        let (lo, hi) = if (a.line, a.col) <= (cursor.line, cursor.col) {
            (a, cursor)
        } else {
            (cursor, a)
        };
        let s = self.doc.line_to_char(lo.line) + lo.col.min(self.line_display_len(lo.line));
        let e = self.doc.line_to_char(hi.line) + hi.col.min(self.line_display_len(hi.line));
        (s < e).then_some((s, e))
    }

    /// 主光标处的词范围（行内字符列区间，词口径与 word_neighbor 一致：
    /// 字母数字或 `_`）。光标在词内向两侧扩展；在词尾向左扩展；不在
    /// 词上返回 None。
    fn word_range_at_cursor(&self) -> Option<(usize, usize)> {
        fn is_word_char(c: char) -> bool {
            c.is_alphanumeric() || c == '_'
        }
        let chars: Vec<char> = self.line_text(self.cursor.line).chars().collect();
        let col = self.cursor.col.min(chars.len());
        let on_word = chars.get(col).copied();
        let before_word = (col > 0).then(|| chars[col - 1]);
        if on_word.is_some_and(is_word_char) {
            let mut s = col;
            while s > 0 && is_word_char(chars[s - 1]) {
                s -= 1;
            }
            let mut e = col;
            while e < chars.len() && is_word_char(chars[e]) {
                e += 1;
            }
            Some((s, e))
        } else if before_word.is_some_and(is_word_char) {
            let mut s = col;
            while s > 0 && is_word_char(chars[s - 1]) {
                s -= 1;
            }
            Some((s, col))
        } else {
            None
        }
    }

    /// B10 Phase 2：添加下一匹配（Ctrl+M，设计 §3.3）。检索文本 = 主
    /// 光标选区（有则用），否则主光标处词；从主光标选区末尾向后线性
    /// 扫描第一个**未占用**实例，扫到文档尾回绕开头（当前选区自身因
    /// 占用判定天然跳过）；命中 → 新增附加光标并让其实例带选区
    /// （anchor=实例起点），纵向滚动收敛让新实例进入视口。不改文档、
    /// 不置脏；`Err` = 拒绝原因（由调用方按界面语言取文案，见
    /// [`crate::editor::EditErr::text`]）。
    pub(crate) fn add_next_match(&mut self) -> Result<bool, EditErr> {
        if self.multi_gesture_blocked() {
            return Ok(false);
        }
        let (needle, scan_from) = if let Some(text) = self.selected_text() {
            let end = self.selection_offsets().map(|(_, e)| e).unwrap_or(0);
            (text, end)
        } else {
            let (ws, we) = self
                .word_range_at_cursor()
                .ok_or(EditErr::CursorNotOnWord)?;
            let line_off = self.doc.line_to_char(self.cursor.line);
            let needle: String = self
                .line_text(self.cursor.line)
                .chars()
                .skip(ws)
                .take(we - ws)
                .collect();
            (needle, line_off + we)
        };
        if self.extra_cursors.len() >= MAX_EXTRA_CURSORS {
            return Err(EditErr::ExtraCursorCap(MAX_EXTRA_CURSORS));
        }
        // 占用区间 = 各光标的选区/落点 + 主光标**当前实例**（选区本身或
        // 光标处词）——环形回绕扫到起点时不得把当前实例再加进来；命中
        // 实例与之相交即跳过（零宽点只在实例**内部**才算占用——贴边
        // 不算，主流同口径）
        let mut occupied: Vec<(usize, usize)> = Vec::new();
        if let Some((s, e)) = self.cursor_selection_offsets(self.anchor, self.cursor) {
            occupied.push((s, e));
        } else if let Some((ws, we)) = self.word_range_at_cursor() {
            let line_off = self.doc.line_to_char(self.cursor.line);
            occupied.push((line_off + ws, line_off + we));
        } else {
            occupied.push((self.cursor_offset(), self.cursor_offset()));
        }
        for ec in &self.extra_cursors {
            occupied.push(
                self.cursor_selection_offsets(ec.anchor, ec.cursor)
                    .unwrap_or((
                        self.doc.line_to_char(ec.cursor.line) + ec.cursor.col,
                        self.doc.line_to_char(ec.cursor.line) + ec.cursor.col,
                    )),
            );
        }
        let is_taken = |ms: usize, me: usize| {
            occupied.iter().any(|&(os, oe)| {
                if os == oe {
                    os > ms && os < me
                } else {
                    ms < oe && os < me
                }
            })
        };
        let hay = self.doc.slice_text(0, self.doc.text_len());
        // 环形扫描：先 [scan_from, 文档尾)，再回绕 [0, scan_from)。
        // str::match_indices 为原生快速搜索，全文一遍 O(n)（设计 §4 #14
        // 的 4M 步封顶按「比照括号匹配」口径由线性原生搜索天然满足）。
        // 单位口径：hay 是 String（字节索引），而 scan_from/占用表是
        // 字符偏移——起点先经 char_to_byte 换算，命中 [字节, 字节+needle
        // 字节数] 再经 byte_to_char 换回字符口径，才与占用表和 ropey
        // 行列 API 对接。曾把字符偏移直接当字节下标切 String：CJK 文档
        // 上 byte index not a char boundary panic 或定位错乱（P145 回归）。
        let scan_from_b = self.doc.char_to_byte(scan_from);
        let mut hit: Option<(usize, usize)> = None;
        for (base, range) in [(scan_from_b, &hay[scan_from_b..]), (0, &hay[..scan_from_b])] {
            for (off, _) in range.match_indices(&needle) {
                let ms = self.doc.byte_to_char(base + off);
                let me = self.doc.byte_to_char(base + off + needle.len());
                if !is_taken(ms, me) {
                    hit = Some((ms, me));
                    break;
                }
            }
            if hit.is_some() {
                break;
            }
        }
        let Some((ms, me)) = hit else {
            return Err(EditErr::NoMoreMatch);
        };
        let sl = self.doc.char_to_line(ms);
        let sc = ms - self.doc.line_to_char(sl);
        let el = self.doc.char_to_line(me);
        let ec = me - self.doc.line_to_char(el);
        self.extra_cursors.push(ExtraCursor {
            cursor: CursorPos { line: el, col: ec },
            anchor: Some(CursorPos { line: sl, col: sc }),
        });
        self.clear_vertical_goal();
        self.sort_dedup_cursors();
        self.break_typing();
        // 纵向收敛让新实例进入视口（ensure_visible 只锚主光标——设计
        // §4 #1——故这里对新增实例单独做一次视觉行收敛；软换行开态下
        // 逻辑行可能对应多个视觉行，必须按新落点的视觉行滚动）。
        // 水平不追：词选区通常落在可视宽度内（折行态水平行程恒 0）。
        let rows_visible = (self.viewport_h / self.line_height()).max(1.0);
        let row = self.visual_row_of(el, ec) as f32;
        if row < self.scroll_top {
            self.scroll_top = row;
        } else if row > self.scroll_top + rows_visible - 1.0 {
            self.scroll_top = row - rows_visible + 1.0;
        }
        self.clamp_scroll();
        Ok(true)
    }

    /// B10 二期（roadmap §9 第 7 行「拆行多选」）：把选区按行拆开——选区触及的
    /// 每一条逻辑行在**正文末尾**各落一条光标，随后打字／退格即逐点同步（走既有
    /// [`Self::multi_edit`] 管线）。不改文档、不置脏、不产快照。
    ///
    /// 守卫与 [`Self::add_next_match`] 同一口径：结构性互斥（折行开态／列块态／
    /// 组字态）静默 `Ok(false)`；面向用户的理由给 `Err`（无选区／超封顶——被拒的
    /// 尝试**全有或全无**，连用户已有的集合都不动，所以清理只能放在守卫之后）。
    /// 只触及一行也是 `Ok(false)` 不改动：这条命令唯一的承诺是「产生多个光标」，
    /// 单行时产生不出第二个，把用户选区吃掉是净损失。
    pub(crate) fn split_selection_by_lines(&mut self) -> Result<bool, EditErr> {
        if self.multi_gesture_blocked() {
            return Ok(false);
        }
        if !self.has_selection() {
            return Err(EditErr::NoSelection);
        }
        // 行区间口径复用 touched_lines()：它已经把「选区末点落在行首 ⇒ 该行不算
        // 触及」与尾随换行的幻影末行两条规则付过学费并钉了用例，这里再算一份
        // 就是本仓第 7 次口径分叉。
        let (first, last) = self.touched_lines();
        if last <= first {
            return Ok(false); // 选区只触及一行（零宽那形在上面就被当成没选区了）
        }
        let count = last - first + 1;
        if count - 1 > MAX_EXTRA_CURSORS {
            return Err(EditErr::ExtraCursorCap(MAX_EXTRA_CURSORS));
        }
        // 主光标留在它自己那一行（区间内原样、区间外夹紧）：`ensure_visible` 只锚
        // 主光标（设计 §4 #1），换行做主光标会让画面跳到用户没看的地方。
        let main_line = self.cursor.line.clamp(first, last);
        // 落点一律只问 line_display_len（＝ Document::line_body_len_chars，O(1)
        // 且不物化整行）。逐行取串在本仓主夹具（单行 50 MB 日志）上＝把整份文件
        // 抄 N 遍——P298 那条账已经把这种写法否掉了。
        let mut extras: Vec<ExtraCursor> = Vec::with_capacity(count - 1);
        for line in first..=last {
            if line == main_line {
                continue;
            }
            let col = self.line_display_len(line);
            extras.push(ExtraCursor {
                cursor: CursorPos { line, col },
                anchor: None,
            });
        }
        // 守卫之后才动状态：整体换新（不是并入）——旧集合留下来会与新集合的
        // 位置撞在一起，而 sort_dedup_cursors 只在附加集内部去重、**从不与主光标
        // 比**，附加光标压在主光标位＝同一行插两份（multi_edit 的干扰判定对"同起点
        // 两个零宽插入"是放行的），屏幕上还看不出来。
        self.extra_cursors = extras;
        let main_col = self.line_display_len(main_line);
        self.cursor = CursorPos {
            line: main_line,
            col: main_col,
        };
        // 主选区必须落掉：留着跨行选区，下一次插入会撞 multi_edit 的
        // range_crosses_lines ⇒ 整批折叠回退单光标 ⇒ 功能看着是坏的。
        self.anchor = None;
        self.clear_vertical_goal(); // 主光标被挪到行末 ⇒ 竖向 goal 作废（同行内水平步进）
        self.sort_dedup_cursors();
        self.break_typing();
        self.ensure_visible();
        Ok(true)
    }
}
