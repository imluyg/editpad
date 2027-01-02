use super::*;

impl EditorCore {
    /// 用新文档整体替换（全部替换时用），保留撤销链以便反悔。
    pub fn replace_whole_document(&mut self, doc: Document) {
        self.snapshot();
        self.doc = doc;
        self.cursor = CursorPos::default();
        self.anchor = None;
        // B10：整体替换后行号坐标系作废，附加光标一并折叠
        self.extra_cursors.clear();
        // 列块与竖向目标同属旧坐标系（与 reset_document 同一唯一维护点）
        self.drop_stale_coordinate_state();
        self.scroll_top = 0.0;
        self.scroll_left = 0.0;
        // 第 60 轮：全部替换后行号与旧内容的对应关系不可信，书签整体作废
        // （撤销仍可经快照找回——书签已随 snapshot() 入栈）
        self.bookmarks.clear();
        self.recompute_max_line_cols();
        // 第 61 轮：经唯一汇点失效——顺带清括号匹配缓存（光标复位 (0,0)，
        // 全部替换后不得吐旧文档的陈旧配对）
        self.invalidate_highlight_from(0);
    }

    /// 把历史版本恢复到当前页（本地文件历史专用）。与整篇替换共用同一条
    /// 快照/高亮失效路径；额外清掉输入法预编辑与旧的查找命中表，避免旧页
    /// 坐标的覆盖层留在新内容上。内容本来就相同则返回 false，不产生空撤销步。
    pub fn restore_whole_document(&mut self, doc: Document) -> bool {
        if self.doc.content_eq(&doc) {
            return false;
        }
        self.replace_whole_document(doc);
        self.preedit = None;
        self.find_hl = Rc::new(FindHitTable::default());
        true
    }

    /// P37：打断当前打字组。凡不经过 [`Self::snapshot`] 的状态变更
    /// （光标移动、选区变更、撤销/重做、焦点离开、点击落点）都必须调用，
    /// 保证组内只有真正连续的单字符输入。
    /// P328：这一处同时清掉**两份**组状态（单光标那个偏移、多光标那串偏移），
    /// 免得新增一条"只清一半"的漏口——集合改动的所有入口（Alt+点击／Ctrl+M／
    /// 拆行多选）本来就都走这里。
    /// ⚠️ 逐点那份有一处**只有**这里能兜住：`Right` 之后再 `Left`，两点落点挪回原处、
    /// 偏移重新对齐 ⇒ 只靠"逐点对齐"判据会误并成一组（用例
    /// `multi_typing_group_broken_by_motion_even_when_offsets_realign` 专钉这一格）。
    /// 反向的独守格是探针「丢掉逐点偏移对齐」红 8 条那批（集合变大／落点漂移时
    /// 只有对齐判据能拒）。两处机制各守各的 case，不是双保险。
    pub(crate) fn break_typing(&mut self) {
        self.typing_run = None;
        self.typing_run_multi = None;
        // P449：光标一挪／集合一改／撤销重做，"刚补上的那个右括号"就不再是
        // 光标处那一个了——清在这里而不是各处自己清，免得又开一条"只清一半"的漏口
        self.auto_closers.clear();
    }

    /// 把一个原文档字符区间替换为 `text`，并按单光标编辑的同一口径迁移书签。
    /// 调用方负责行尾归一、光标落点、快照与高亮/折行失效；这里只做正文与书签。
    pub(crate) fn replace_char_range_preserving_bookmarks(
        &mut self,
        start: usize,
        end: usize,
        text: &str,
    ) {
        let len = self.doc.text_len();
        let start = start.min(len);
        let end = end.clamp(start, len);
        let s_line = self.doc.char_to_line(start);
        let s_col = start - self.doc.line_to_char(s_line);
        let e_line = self.doc.char_to_line(end);
        // 跨行区间的净消失行数只由两端行号决定（见 vanished_lines 的注释）：
        // 末点落在下一行行首时，该行内容虽幸存，它前面的换行仍被吃掉了一行。
        let replaced_span = (e_line > s_line).then(|| (s_line, s_col > 0, e_line, e_line - s_line));
        if end > start {
            self.doc.remove_range(start, end);
        }
        if !text.is_empty() {
            self.doc.insert(start, text);
        }
        if let Some((sa, keeps, eb, van)) = replaced_span {
            self.remap_replaced_span(sa, keeps, eb, van);
        }
        let (new_lines, _) = measure_insertion(text);
        if new_lines > 0 {
            self.remap_shift_below(s_line, new_lines as isize);
        }
    }

    /// 在光标处插入文本（先吃掉当前选区）。支持多行文本。
    /// P9：入文前把 `\r\n` / `\n` / 孤立 `\r` 统一归一为文档主导行尾，
    /// 回车（插 `\n`）、输入法上屏、剪贴板粘贴共用本入口，不再产生混合行尾。
    /// P37 打字成组：仅当「上一操作就是本组内的一次合格插入、本次也是
    /// 单个非换行字符、无选区、插入点恰好接在上次结束处」才并入当前组
    /// （跳过快照，一次撤销撤掉整段连续输入）；换行、粘贴（多字符）、
    /// 选区替换一律开新组。
    pub fn insert_str(&mut self, text: &str) {
        self.clear_vertical_goal(); // 第 73 轮 ⑯：编辑 = 非竖向操作，清 goal
        let text = self.doc.line_ending().normalize(text);
        let single = {
            let mut it = text.chars();
            match (it.next(), it.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            }
        };
        let at = self.doc.line_to_char(self.cursor.line) + self.cursor.col;
        let merges = match (self.typing_run, single) {
            (Some(run_end), Some(c)) => {
                !editpad_core::is_line_break(c)
                    && self.selection_offsets().is_none()
                    && at == run_end
            }
            _ => false,
        };
        // 本次插入是否合格为「组内一员」——决定下一字符能否继续并入
        // 行界全集以 core 的 `is_line_break` 为准（LF/CR 与 VT/FF/NEL/LS/PS 七种）：
        // 异体行界同样是 ropey 的行分隔，若只排 `\n`/`\r`，连续输入会把跨行界
        // 的字并进同一个撤销组，覆写态还会把它当普通字吃掉光标处字符（R-11 尾族）。
        let eligible = matches!(single, Some(c) if !editpad_core::is_line_break(c))
            && self.selection_offsets().is_none();
        // O-4：本次是否为「纯插入」——既不替换选区、也不在覆写态吃字。
        // 只有那两种情形会**删掉**内容让行净变窄，高水位才可能过估。
        let pure_insert = !self.overwrite && self.selection_offsets().is_none();
        let snapshot_taken = !merges;
        if !merges {
            self.snapshot();
        }
        self.typing_run = None; // 插入成功且合格后在本函数末尾重立

        // P125 覆写模式：单字符、无选区、行内有字符时先吃掉光标处字符
        // 再走常规插入（净长度不变 → 打字成组/光标推进/书签映射全兼容）；
        // 行尾与任何行界单元（含异体行界）不参与（在行尾照常追加）。多字符（粘贴/IME 上屏）
        // 恒为插入，与主流编辑器一致。
        let overwrite_char = if self.overwrite {
            match single {
                Some(c)
                    if !editpad_core::is_line_break(c) && self.selection_offsets().is_none() =>
                {
                    let body_len = self.line_display_len(self.cursor.line);
                    if self.cursor.col < body_len {
                        self.char_at(at)
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        if overwrite_char.is_some() {
            // remove_range 收**字符**下标（Document 的索引口径恒为字符），
            // 传 len_utf8() 会在非 ASCII 字符上多吃 1~3 个字符，且文档结尾处
            // 直接越界（ropey 内部 unwrap，release 也 panic）
            self.doc.remove_range(at, at + 1);
        }

        let (start_offset, end_offset) = self.selection_offsets().unwrap_or_else(|| {
            let at = self.doc.line_to_char(self.cursor.line) + self.cursor.col;
            (at, at)
        });
        let first_line = self.doc.char_to_line(start_offset);
        let base_col = start_offset - self.doc.line_to_char(first_line);
        self.anchor = None;
        // 正文与书签走统一替换步骤（多光标批量引擎也走这一份）。
        self.replace_char_range_preserving_bookmarks(start_offset, end_offset, &text);
        // 推进光标到插入文本的末尾（EOL 单元感知，CRLF 算一次换行）
        let (new_lines, tail_cols) = measure_insertion(&text);
        // O-5：向折行索引**申报**受影响的逻辑行闭区间 `[first_line,
        // first_line + new_lines]`——与下面 `raise_max_line_cols` 用的是同一段
        // 行区间，两处口径不各算一份。申报成立时软换行索引只做按行平移 +
        // 重算这几行，不再整表重算（回车键的开态成本因此从 O(文档行数) 回到
        // O(受影响行)）。
        self.invalidate_highlight_span(start_offset, Some((first_line, first_line + new_lines)));
        self.cursor = if new_lines > 0 {
            CursorPos {
                line: first_line + new_lines,
                col: tail_cols,
            }
        } else {
            CursorPos {
                line: first_line,
                col: base_col + tail_cols,
            }
        };
        // P13：受影响行（插入跨行时含沿途各行）宽度只上调高水位
        self.raise_max_line_cols(first_line..=self.cursor.line);
        // O-4：纯插入只会让受影响行变宽，而上面那一步已经把新宽度并入高
        // 水位，所以本轮 `snapshot()` 顺手置的 stale 标记是**纯浪费**。必须
        // 在这里复位：本函数尾部的 `ensure_visible` 会当场走
        // clamp_scroll_horizontal，标记还在就立刻全扫一遍（首次插入时
        // `max_cols_checked` 为 None 视为已过冷却窗，所以是**每组第一个字符
        // 就扫**，之后每过 500ms 冷却窗再扫一次；台账记 50MB 文档 50~100ms）。
        // 只在「本轮确实由 snapshot 置起」时复位——组内合并插入不走快照，
        // 那时若也复位，会把**上一轮**合法置起的待扫标记吞掉。
        // 覆写可能把宽字形换成窄字形、带选区的插入是「删旧 + 插新」，两者都
        // 可能让高水位过估 → 标记保留，惰性收敛照旧。
        if snapshot_taken && pure_insert {
            self.max_cols_stale = false;
        }
        // P37：合格单字符插入把组延伸到新的结束偏移；换行/粘贴/选区替换
        // 保持 None——下一字符开新组
        self.typing_run = if eligible {
            Some(start_offset + 1)
        } else {
            None
        };
        self.ensure_visible();
    }

    /// 用给定文本替换当前选区；无选区时退化为插入。
    pub fn replace_selection(&mut self, text: &str) {
        self.insert_str(text);
    }

    /// 普通回车的纯规划：继承行首缩进（至多到光标列）；有选区时替换选区。
    /// 返回的文本已归一为文档主导行尾，落点为插入文本末尾。
    fn plan_plain_enter(&self, cursor: CursorPos, anchor: Option<CursorPos>) -> EnterEdit {
        let line = cursor.line;
        let body = self.line_body_without_eol(line);
        let indent_len = body
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .count()
            .min(cursor.col);
        let mut text = String::from("\n");
        text.extend(body.chars().take(indent_len));
        let text = self.doc.line_ending().normalize(&text);
        let (start, end) = self
            .cursor_selection_offsets(anchor, cursor)
            .unwrap_or_else(|| {
                let at = self.doc.line_to_char(line) + cursor.col;
                (at, at)
            });
        let caret = text.chars().count();
        EnterEdit {
            start,
            end,
            text,
            caret,
        }
    }

    /// 智能回车/续写文本中，插入文本内“下一行第 `col` 列”的字符偏移。
    /// 文本已归一为文档行尾，CRLF 要按两个字符跨过首个换行单元。
    fn enter_caret_after_first_line(text: &str, col: usize) -> usize {
        let mut it = text.chars().peekable();
        let mut idx = 0usize;
        while let Some(c) = it.next() {
            idx += 1;
            if c == '\r' {
                if it.peek() == Some(&'\n') {
                    it.next();
                    idx += 1;
                }
                break;
            }
            if c == '\n' {
                break;
            }
        }
        (idx + col).min(text.chars().count())
    }

    /// 一份回车的统一规划：单光标入口与多光标批处理共用，不修改文档。
    /// 返回的区间与落点都是原文档坐标；文本已按文档主导行尾归一。
    pub(crate) fn plan_enter_edit(
        &self,
        cursor: CursorPos,
        anchor: Option<CursorPos>,
        mode: EnterMode,
    ) -> EnterEdit {
        match mode {
            EnterMode::Plain => self.plan_plain_enter(cursor, anchor),
            EnterMode::Smart => {
                if self.cursor_selection_offsets(anchor, cursor).is_some() || self.has_block() {
                    return self.plan_plain_enter(cursor, anchor);
                }
                let line = cursor.line;
                let body = self.line_body_without_eol(line);
                let indent: String = body
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .collect();
                let unit = editpad_core::indent_unit_with(
                    &indent,
                    self.leading_ws_samples(),
                    self.tab_behavior,
                    self.tab_width,
                );
                let facts = editpad_core::EnterFacts::from_line(
                    self.highlight_syntax_name().as_deref(),
                    &body,
                    cursor.col,
                    unit,
                );
                let plan = editpad_core::enter_plan(&facts.probe());
                let text = self.doc.line_ending().normalize(&plan.insert);
                let caret = Self::enter_caret_after_first_line(&text, plan.caret_col_next_line);
                let at = self.doc.line_to_char(line) + cursor.col;
                EnterEdit {
                    start: at,
                    end: at,
                    text,
                    caret,
                }
            }
            EnterMode::Markdown => {
                let line = cursor.line;
                if self.markdown_line_is_code(line) {
                    return self.plan_plain_enter(cursor, anchor);
                }
                let line_start = self.doc.line_to_char(line);
                let body = self.line_body_without_eol(line);
                match editpad_core::markdown::quote_list_enter_action(&body) {
                    Some(editpad_core::markdown::MdListEnter::Exit {
                        marker_start,
                        marker_end,
                    }) => {
                        // 退出这一层：摘掉标记后再按普通回车。新行的缩进只看光标前
                        // 仍保留的前缀（标记在光标处，删掉后不参与行首空白）。
                        let prefix: String = body.chars().take(marker_start).collect();
                        let indent_len = prefix
                            .chars()
                            .take_while(|c| matches!(c, ' ' | '\t'))
                            .count()
                            .min(marker_start);
                        let indent: String = body.chars().take(indent_len).collect();
                        let text = self.doc.line_ending().normalize(&format!("\n{indent}"));
                        let caret = text.chars().count();
                        EnterEdit {
                            start: line_start + marker_start,
                            end: line_start + marker_end,
                            text,
                            caret,
                        }
                    }
                    Some(editpad_core::markdown::MdListEnter::Next { prefix, from_col })
                        if cursor.col >= from_col =>
                    {
                        let (start, end) = self
                            .cursor_selection_offsets(anchor, cursor)
                            .unwrap_or_else(|| {
                                let at = self.doc.line_to_char(line) + cursor.col;
                                (at, at)
                            });
                        let text = self.doc.line_ending().normalize(&format!("\n{prefix}"));
                        let caret = text.chars().count();
                        EnterEdit {
                            start,
                            end,
                            text,
                            caret,
                        }
                    }
                    _ => self.plan_plain_enter(cursor, anchor),
                }
            }
        }
    }

    /// 把一份回车规划落到文档上：一次快照、经共享替换步骤、按规划设光标。
    fn apply_enter_edit(&mut self, edit: EnterEdit) {
        let start = edit.start.min(self.doc.text_len());
        let end = edit.end.clamp(start, self.doc.text_len());
        self.snapshot();
        self.typing_run = None;
        self.replace_char_range_preserving_bookmarks(start, end, &edit.text);
        let inserted = edit.text.chars().count();
        let target = (start + edit.caret.min(inserted)).min(self.doc.text_len());
        self.anchor = None;
        self.cursor = self.pos_at_offset(target);
        self.max_cols_stale = true;
        self.invalidate_highlight_from(start);
        self.ensure_visible();
    }

    /// P121 智能缩进回车：插入「换行 + 当前行行首空白」。
    ///
    /// 继承口径 = 行首到首个非空白字符（仅空格/Tab 计入），再与光标列取
    /// 较小者——光标停在行首空白内时只带到光标处，不把其后的空白拖到
    /// 新行。整体文本走 insert_str 统一入口：EOL 归一为主导行尾（P9）、
    /// 换行开新撤销组（P37）、跨行选区替换的书签再映射全部继承。
    pub fn enter(&mut self) {
        let edit = self.plan_enter_edit(self.cursor, self.anchor, EnterMode::Plain);
        self.apply_enter_edit(edit);
    }

    /// P458（语言适配档5）：回车补一档（编辑面）。判据全在 core 的 `editpad_core::indent`，
    /// 这里只做三件事：量事实、落文本、把光标放到「下一行第几列」。
    ///
    /// 与 [`enter`](Self::enter) 的关系：`enter()` 一字未动，这条是**并排的另一个入口**，
    /// 由设置 `smart_indent`（默认关）决定走哪个。core 那侧还有 `Plain` 一支，它产出的
    /// 文本与 `enter()` 逐字相同——所以"名单外的语言即使把设置打开也等于没开"。
    pub fn enter_smart(&mut self) {
        // 有选区／列块态＝不走智能缩进，交回旧的 `enter()`。
        // 这一格不是防御过头：`insert_str` 会先把选区整块替换掉，替换的**行数**取决于
        // 选区跨了几行，而我下面按"起点行的下一行"放光标——跨行选区一进来那个算式就不成立。
        // （多光标不必在这里管：`apply_edit` 的多光标存活名单本来就不含回车，
        //   它在那一层已经折叠成单光标。）
        let mode = if self.has_selection() || self.has_block() {
            EnterMode::Plain
        } else {
            EnterMode::Smart
        };
        let edit = self.plan_enter_edit(self.cursor, self.anchor, mode);
        self.apply_enter_edit(edit);
    }

    /// 文档自己那一档，给反缩进当尺用（`smart_indent` 开着时才会被问）。
    ///
    /// 拿不到证据（全文没有一行带缩进）、或这份文件是制表符起的头 ⇒ 返回 `None`
    /// ＝调用方保持"至多剥 `TAB_STOP_COLS` 个空格"的多年行为。制表符那一路本来
    /// 就先剥一个 `\t`，不需要宽度这个数，所以也不必替它编一个。
    ///
    /// ⚠️ 与 [`enter_smart`](Self::enter_smart) 用的是**同一个** core 判据
    /// （`editpad_core::dominant_indent`）＋同一份行首空白采样——两边各算一份就是
    /// 本仓被咬过多次的"两份判据各说各话"那一族。
    pub(crate) fn doc_indent_step(&self) -> Option<usize> {
        match editpad_core::dominant_indent(self.leading_ws_samples()) {
            Some(editpad_core::IndentUnit::Spaces(n)) => Some(n),
            _ => None,
        }
    }

    /// 逐行的**行首空白**，给 `dominant_indent` 当证据。
    ///
    /// 每行只读"开头那连续一串空白"（按字符索引走，不复制整行），所以大文档里
    /// 按一次回车不会变成一次全文扫描；行数上界由 core 的 `INDENT_SAMPLE_LINES` 管，
    /// 那里也写明了为什么这一档刻意不缓存。
    fn leading_ws_samples(&self) -> impl Iterator<Item = String> + '_ {
        (0..self.doc.line_count()).map(move |i| {
            let start = self.doc.line_to_char(i);
            let mut ws = String::new();
            let mut has_content = false;
            // 手写循环而不是 `take_while`：后者会把第一个不满足的字符
            // **吃掉**，于是"空白后面是什么"就读不到了。
            for c in self.doc.chars_from(start) {
                if matches!(c, ' ' | '\t') {
                    ws.push(c);
                } else {
                    has_content = !editpad_core::is_line_break(c);
                    break;
                }
            }
            // 空白之后是行界（或文档尾）⇒ 这是纯空白行：交回空串让
            // `dominant_indent` 当"没有证据"。不能让纯空白行交出它那串空白——
            // 那与一条真正缩进同样格数的行采样出来一模一样，一行残留空格
            // 就能把整份文件的步长判成 1/2 格（回车/反缩进按那个宽度写）。
            if has_content {
                ws
            } else {
                String::new()
            }
        })
    }

    /// Markdown 页的回车＝**接住列表与引用**（编辑面）。
    ///
    /// 三种落点：① 列表项且已有正文 ⇒ 新行给同样的标记（有序进位、任务框给**空框**；
    /// 在引用块里就连栏一起接，`> - 甲` → `> - `）；② 空的列表项／空的引用栏 ⇒
    /// 退出**那一层**（引用里的空列表项只摘列表那截、留着栏，再按一次才退栏）；
    /// ③ 其余（普通行、或光标还停在标记之前）⇒ 与 [`enter`](Self::enter) 逐字一致。
    ///
    /// 判据本身在 core 的 [`editpad_core::markdown::quote_list_enter_action`]
    /// （非引用行原样交回 `list_enter_action`，与预览解析器同一模块），这里只管落到文档上。
    pub fn enter_markdown(&mut self) {
        let edit = self.plan_enter_edit(self.cursor, self.anchor, EnterMode::Markdown);
        self.apply_enter_edit(edit);
    }

    /// Markdown 页的包／解行内标记（编辑面）：粗体／斜体／行内代码／删除线／链接
    /// 共用这一台机器，判据在 core 的 [`editpad_core::markdown::wrap_action`]
    /// （与预览解析器同一模块），这里只管把它的产出落到文档上。
    ///
    /// 替换范围＝选区再向前吃 `head_cut` 个字符、向后吃 `tail_cut` 个字符——解包时
    /// 那两截记号本来就长在选区外面（`**甲**` 里第二次按粗体，选区只剩 `甲`）。
    ///
    /// 走 [`apply_tool`](Self::apply_tool) 那套手工替换而不是 `insert_str`：记号只增
    /// 不减行（替换文本与选区的换行数相同），于是行号与书签的映射本来就不必动，
    /// 而 `insert_str` 会把选区吃掉后清掉锚点——这里要的恰恰是「换完仍然选中正文」。
    pub fn wrap_selection(&mut self, m: editpad_core::markdown::MdInlineMarker) -> bool {
        use editpad_core::markdown::wrap_action;
        let (sel_start, sel_end) = match self.selection_offsets() {
            Some((s, e)) if s < e => (s, e),
            // 没有选区＝在光标处落一对空记号（零宽的 anchor 不当选区用）
            _ => {
                let off = self.cursor_offset();
                (off, off)
            }
        };
        // 邻接窗只取记号串那么长的一截，直接从绳上切——不物化整行（单行 50 MB 的
        // 日志取整行串是本仓禁项，P298 立下的口径）。
        let win = editpad_core::markdown::WRAP_CONTEXT_CHARS;
        let before = self
            .doc
            .slice_text(sel_start.saturating_sub(win), sel_start)
            .to_string();
        let after = self
            .doc
            .slice_text(sel_end, (sel_end + win).min(self.doc.text_len()))
            .to_string();
        let body =
            (sel_start < sel_end).then(|| self.doc.slice_text(sel_start, sel_end).to_string());
        let edit = wrap_action(body.as_deref(), &before, &after, m);
        let start = sel_start.saturating_sub(edit.head_cut);
        let end = (sel_end + edit.tail_cut).min(self.doc.text_len());
        self.snapshot();
        self.doc.remove_range(start, end);
        self.doc.insert(start, &edit.text);
        self.invalidate_highlight_from(start);
        match edit.select {
            Some((off, len)) => {
                let at = start + off;
                let line = self.doc.char_to_line(at);
                self.select_span_quiet(line, at - self.doc.line_to_char(line), len);
            }
            None => {
                // 只落光标：零宽不算选区（`anchor = None` 与 apply_tool 同口径）
                let at = (start + edit.caret).min(self.doc.text_len());
                let line = self.doc.char_to_line(at);
                self.anchor = None;
                self.cursor = CursorPos {
                    line,
                    col: at - self.doc.line_to_char(line),
                };
            }
        }
        self.ensure_visible();
        true
    }

    /// P122 无选区 Ctrl+C/X 的整行取词：当前行原文（含本行行尾单元，
    /// 幻影末行返回空串）。复制/剪切共用，不改文档、不置脏。
    pub fn current_line_copy_text(&self) -> String {
        self.doc.line_str(self.cursor.line).to_string()
    }

    /// P322：某行的**行首空白串**——走到第一个非空白字符为止。粘贴对齐拿这个
    /// 当目标缩进（开关的生效点在 `Message::Pasted`，算式在 core 侧一份）。
    ///
    /// 两个形状是被本仓的既有账决定的：
    /// - 走 `doc.chars_from` 的零拷贝字符流，**不物化整行**——主用例是单行
    ///   50 MB 的日志，为拿"行首那点空白"去 `line_str` 会把整份文件抄一遍
    ///   （P298 立下的口径）；
    /// - 行尾符不算缩进：空行的字符流第一个就是行界，它 `is_whitespace` 为真，
    ///   不收口就会把换行当缩进粘进正文。收口判据用 [`editpad_core::is_line_break`]
    ///   那**一份**（定案 R-11＝读按全集：VT/FF/NEL/LS/PS 都是行界）——M8 之前这里
    ///   只比 `\n`/`\r`，于是"以异体行界收尾的空行"会把那个行界连同下一行的缩进
    ///   一起交出去＝粘贴凭空多出一个换行。
    ///
    /// 上限纯属兜底：正常缩进远到不了这么多字符。
    pub(crate) fn line_leading_whitespace(&self, line: usize) -> String {
        const MAX_INDENT_SCAN_CHARS: usize = 4096;
        let line = line.min(self.doc.line_count().saturating_sub(1));
        let mut out = String::new();
        for c in self.doc.chars_from(self.doc.line_to_char(line)) {
            if editpad_core::is_line_break(c) || !c.is_whitespace() {
                break;
            }
            if out.chars().count() >= MAX_INDENT_SCAN_CHARS {
                break;
            }
            out.push(c);
        }
        out
    }

    /// P122 删词：Ctrl+Backspace 删到词首 / Ctrl+Delete 删到词尾。
    ///
    /// - 有选区：退化为普通退格/删除（删选区，主流口径）；
    /// - 词边界复用 [`Self::word_neighbor`]（与 Ctrl+←/→ 同源）；
    /// - 删除经 delete_selection 统一管线（快照、跨行书签再映射、
    ///   光标落点全部继承），删除前先打断打字组（P37）。
    pub fn delete_word(&mut self, left: bool) -> bool {
        if self.selection_offsets().is_some() {
            return if left {
                self.backspace()
            } else {
                self.delete_forward()
            };
        }
        let Some((line, col)) = self.word_neighbor(left) else {
            return false; // 文档边缘无从删
        };
        if line == self.cursor.line && col == self.cursor.col {
            return false;
        }
        self.break_typing(); // P37：删词打断打字组
        self.anchor = Some(CursorPos { line, col });
        self.delete_selection()
    }
    /// P128 选区文本工具：Base64/URL 编解码与 MD5/SHA-256 摘要。
    ///
    /// - 仅作用于非空选区（无选区 → Err 提示）；
    /// - 摘要输出小写十六进制并替换选区；解码失败 → Err 不动文档；
    /// - 结果（按文档主导行尾归一后）与原文相同时幂等 no-op（Ok(false) 不产快照）；
    /// - 转换后选区保持覆盖新文本（与 convert_case 同款偏移重建）。
    ///
    /// 与 `insert_str` 同一套文本不变量：解码结果可能带 CRLF/LF（甚至把多行
    /// 压成一行、或把一行展开成多行），入文前先按文档主导行尾归一；跨行替换
    /// 与新增行都走既有书签再映射，不能留下错行或越界的旧书签。
    pub fn apply_tool(&mut self, kind: ToolKind) -> Result<bool, EditErr> {
        let (start, end) = match self.selection_offsets() {
            Some((s, e)) if s < e => (s, e),
            _ => return Err(EditErr::NoSelection),
        };
        let src = self.doc.slice_text(start, end);
        let out = match kind {
            ToolKind::ToolBase64Encode => editpad_core::toolkit::base64_encode(src.as_bytes()),
            ToolKind::ToolBase64Decode => {
                let bytes = editpad_core::toolkit::base64_decode(&src)
                    .ok_or(EditErr::Base64DecodeInvalid)?;
                String::from_utf8(bytes).map_err(|_| EditErr::Base64DecodeNotUtf8)?
            }
            ToolKind::ToolUrlEncode => editpad_core::toolkit::url_encode(&src),
            ToolKind::ToolUrlDecode => {
                editpad_core::toolkit::url_decode(&src).ok_or(EditErr::UrlDecodeInvalid)?
            }
            ToolKind::ToolMd5 => editpad_core::toolkit::md5_hex(src.as_bytes()),
            ToolKind::ToolSha256 => editpad_core::toolkit::sha256_hex(src.as_bytes()),
        };
        // Base64 可把任意换行解码出来，URL 解码的 `%0A`／`%0D%0A` 更是直接
        // 引入异种行尾；与粘贴/输入同口径，先在入文前归一到文档主导行尾。
        let out = self.doc.line_ending().normalize(&out);
        if out == src {
            return Ok(false); // 幂等 no-op
        }
        // 与 insert_str 的 replaced_span 同口径：跨行选区被替换时先记录
        // 起点行是否还有前缀、终点行与净消失行数，供书签重映射。
        let replaced_span = self.ordered_selection().and_then(|(s, e)| {
            (e.line > s.line).then(|| {
                let vanished = Self::vanished_lines(s, e);
                (s.line, s.col > 0, e.line, vanished)
            })
        });
        let (new_lines, _) = measure_insertion(&out);
        let had_selection = self.has_selection();
        self.snapshot();
        self.doc.remove_range(start, end);
        self.doc.insert(start, &out);
        let first_line = self.doc.char_to_line(start);
        if let Some((sa, keeps, eb, van)) = replaced_span {
            self.remap_replaced_span(sa, keeps, eb, van);
        }
        // 输出自身的换行把替换结果行之后的坐标整体下推（同一行内展开也适用）。
        self.remap_shift_below(first_line, new_lines as isize);
        self.invalidate_highlight_from(start);
        // 摘要/编码可能大幅改变长度——列高水位交惰性收敛（P45 口径）
        self.max_cols_stale = true;
        if had_selection {
            let end_off = start + out.chars().count();
            let sl = self.doc.char_to_line(start);
            let sc = start - self.doc.line_to_char(sl);
            let el = self.doc.char_to_line(end_off.min(self.doc.text_len()));
            let ec = end_off.min(self.doc.text_len()) - self.doc.line_to_char(el);
            self.anchor = Some(CursorPos { line: sl, col: sc });
            self.cursor = CursorPos { line: el, col: ec };
        } else {
            self.anchor = None;
        }
        self.ensure_visible();
        Ok(true)
    }

    /// 把选区起点放到 `(line, col)` 并向右延伸 `len_chars` 个字符形成新选区，
    /// 并把出发点记进跳转历史（P312）。
    pub fn select_span(&mut self, line: usize, col: usize, len_chars: usize) {
        self.select_span_nav(line, col, len_chars, true);
    }

    /// [`Self::select_span`] 的同一条走线，唯一差别＝**不记跳转历史**。
    ///
    /// 给「编辑动作顺手把结果选上」的场合用（Markdown 包行内标记、空列表项回车退栏）。
    /// 那些落点不是用户跳过去的，记进历史等于让 `Alt+←` 跳回一个他从没到过的地方——
    /// 与 `nav_tests::typing_and_arrow_keys_do_not_fill_the_history` 同一条约束。
    pub fn select_span_quiet(&mut self, line: usize, col: usize, len_chars: usize) {
        self.select_span_nav(line, col, len_chars, false);
    }

    /// ⚠️ 坐标先夹紧：`line`/`col` 来自**外部表**（「查找全部」面板、FIF 结果、
    /// 书签跳转），而那些表与正文不同源——`undo()` 就不清命中表（台账记过的既有
    /// 口径）。旧写法把越界行号原样挂进 `anchor`/`cursor`，界面看着正常、下一次
    /// 编辑动作才在 ropey 的 `line_to_char` 上炸（实测：`select_span(9999, 0, 3)`
    /// 本身不 panic，紧跟一个 `insert_str` 必 panic）。收敛点放在这里＝所有入口
    /// 共用（`goto_match_index`／`step_match`／`FifGoto`），不各写一份守卫。
    fn select_span_nav(&mut self, line: usize, col: usize, len_chars: usize, record_nav: bool) {
        self.break_typing(); // P37：选区变更打断组（查找跳转/替换当前都经此）
        if record_nav {
            self.note_nav_origin(); // P312：查找命中跳转 = 一次远距离跳转
        }
        self.clear_block(); // 第 67 轮：块态与单选区互斥
        self.collapse_multi(); // B10：选区跳转重置为单光标（白名单外动作）
        let line = line.min(self.doc.line_count().saturating_sub(1));
        let col = col.min(self.line_display_len(line));
        let start = CursorPos { line, col };
        let mut cur = start;
        let mut remain = len_chars;
        while remain > 0 {
            let line_len = self.line_display_len(cur.line);
            let room = line_len.saturating_sub(cur.col);
            if room >= remain {
                cur.col += remain;
                remain = 0;
            } else if cur.line + 1 < self.doc.line_count() {
                remain -= room + 1; // 吃掉换行符
                cur.line += 1;
                cur.col = 0;
            } else {
                cur.col = line_len;
                break;
            }
        }
        self.anchor = Some(start);
        self.cursor = cur;
        self.ensure_visible();
    }

    /// 全文字符偏移处的字符；越界返回 None
    /// （ropey 切片越界会 panic，探测相邻字符前必须先夹紧）。
    pub(crate) fn char_at(&self, offset: usize) -> Option<char> {
        if offset >= self.doc.text_len() {
            return None;
        }
        self.doc.slice_text(offset, offset + 1).chars().next()
    }

    /// 光标偏移处是否为完整的 CRLF 换行单元（`\r\n` 相邻成对）。
    pub(crate) fn is_crlf_at(&self, offset: usize) -> bool {
        self.char_at(offset) == Some('\r') && self.char_at(offset + 1) == Some('\n')
    }

    /// 全文字符偏移处的光标位置。调用方须保证 `offset <= text_len()`。
    fn pos_at_offset(&self, offset: usize) -> CursorPos {
        let line = self.doc.char_to_line(offset);
        CursorPos {
            line,
            col: offset - self.doc.line_to_char(line),
        }
    }

    // ---------- P449（路线图 B11）：括号自动配对 ----------
    // 判据（补对／越过／照常）住在 `editpad_core::pairing`，这一侧只做三件事：
    // 现量探针、落笔、撤销成组。分开是为了不开窗口就能把整张取舍表逐臂钉死。

    /// 把"这一击该怎么办"的全部已知事实现量成一份探针。
    ///
    /// 相邻两个字符走 [`Self::char_at`] 点查，**不物化整行**（这条判据每按一下
    /// 都要跑，P298 那一族"每帧抄整行"就是这么来的）。
    pub(crate) fn pair_probe(&self, typed: char) -> editpad_core::pairing::PairProbe {
        let at = self.cursor_offset();
        editpad_core::pairing::PairProbe {
            typed,
            before: if at == 0 { None } else { self.char_at(at - 1) },
            after: self.char_at(at),
            auto_closer: self.auto_closers.last().copied(),
            // "有选区"的口径与 insert_str 的成组判据同一份（那里问的也是这个）
            has_selection: self.has_selection(),
            overwrite: self.overwrite,
            composing: self.preedit.is_some(),
            in_block: self.block_sel.is_some(),
            has_extra_cursors: self.has_multi(),
        }
    }

    /// 补上一对括号，光标留在两者之间。
    ///
    /// ⚠️ 分两次**单字符** `insert_str`，不是一次插 `"()"`：P37 的成组判据要求
    /// 载荷恰为一个字符，一次塞两个字符会①凭空开一个新的撤销快照、②把组结束
    /// 偏移写成 `start_offset + 1`——那个 `+1` 只对单字符成立，于是往后打的每个字
    /// 都各占一步撤销。两次单字符插入因此不是啰嗦，是这一格的全部难度。
    pub(crate) fn insert_pair(&mut self, open: char, close: char) {
        self.insert_str(&open.to_string());
        self.insert_str(&close.to_string());
        // 光标退回中间：第二个字符（闭括号）刚插在它前面
        let between = self.cursor_offset() - 1;
        self.cursor = self.pos_at_offset(between);
        self.auto_closers.push(close);
        // 重新 arm 打字组——`insert_str` 把组结束写在了闭括号**之后**，光标退回来
        // 之后下一个字符必须接得上这一组（护栏：a_paired_insert_stays_in_one_undo_group…）
        self.typing_run = Some(between);
        self.ensure_visible();
    }

    /// 越过本功能刚补的那个右括号：不吃字符、不记跳转历史、不碎打字组。
    ///
    /// 只消费栈顶那一个：越过内层后外层自动闭括号仍在栈里，外层若是同字符
    /// 才能继续越，若是别的字符（`([]`）也不会被整串吞掉；栈空后再打的闭
    /// 括号就是普通输入，紧邻的用户既有闭括号不归本功能管。
    ///
    /// ⚠️ 不走 `apply_motion`——那条会 `break_typing`，把刚开的打字组碎成两步撤销；
    /// 也不走 `jump_to_matching_bracket`——那条会 `note_nav_origin`，而"一个手势只留
    /// 一条历史记录"是 P448 立下的规矩，打字不是跳转。
    pub(crate) fn skip_auto_closer(&mut self) {
        self.auto_closers.pop();
        self.clear_vertical_goal(); // 非竖向操作，与 insert_str/backspace 同口径
        let after = self.cursor_offset() + 1;
        self.cursor = self.pos_at_offset(after);
        self.typing_run = Some(after);
        self.ensure_visible();
    }

    /// 退格时把整对删掉——只有光标恰好坐在本功能补的那对括号中间才算。
    ///
    /// 做法＝造一个正好罩住这两个字符的选区，再走既有 `delete_selection`：
    /// 单快照（一次撤销整步回来）、书签与高亮失效、`anchor` 收尾全是现成的，
    /// 不在这里重写第二份。判据那半在 core，含"左侧必须是配对开括号"这道闸——
    /// 缺了它就会把 `(x|)` 的退格变成连 `x` 一起删。
    fn delete_auto_pair(&mut self) -> bool {
        if !editpad_core::pairing::pair_deletes_whole_pair(&self.pair_probe('\u{8}')) {
            return false;
        }
        let at = self.cursor_offset();
        if at == 0 {
            return false;
        }
        // 只弹出被这次整对删消耗的栈顶：嵌套自动补对（`([])`）删掉内层后，
        // 外层仍是本功能补的那一对，第二下退格该继续删它；用户手打的外层
        // 从未入栈，自然不会被连坐。
        self.auto_closers.pop();
        self.anchor = Some(self.pos_at_offset(at - 1));
        self.cursor = self.pos_at_offset(at + 1);
        self.delete_selection()
    }

    /// 退格。返回是否真的删除了内容——文档原点且无选区时是静默 no-op，
    /// 应用层须以返回值判定置脏/自动保存，不得把空操作当编辑。
    pub fn backspace(&mut self) -> bool {
        self.clear_vertical_goal(); // 第 73 轮 ⑯：编辑 = 非竖向操作，清 goal
        if self.delete_selection() {
            return true;
        }
        // P449：光标坐在刚补的那对括号中间时，退格删整对（单快照＝一步撤销回来）
        if self.delete_auto_pair() {
            return true;
        }
        if self.cursor == CursorPos::default() {
            return false;
        }
        self.snapshot();
        // 第 60 轮：col==0 且非首行 = 将删掉换行单元并上一行（书签取并集）
        let merges_up = self.cursor.col == 0 && self.cursor.line > 0;
        self.move_local(Motion::Left);
        let start = self.doc.line_to_char(self.cursor.line) + self.cursor.col;
        // P9：跨行回退落在 CRLF 上时把 `\r\n` 当一个换行单元整体移除。
        // 旧行为只删一半字符：第一下视觉无反应，第二下才真正并行的两行。
        let end = start + 1 + usize::from(self.is_crlf_at(start));
        self.doc.remove_range(start, end);
        if merges_up {
            // 幸存行 = 当前行（move_local 已回退到上一行），被吞行 = 下一行
            self.remap_merge_pair(self.cursor.line, self.cursor.line + 1);
        }
        // O-5：受影响行 = 并行后的幸存行，与下面 `raise_max_line_cols` 同一段
        self.invalidate_highlight_span(start, Some((self.cursor.line, self.cursor.line)));
        // P13：并行后的新行可能更宽（也可能只是收缩——高水位不回退）
        self.raise_max_line_cols(self.cursor.line..=self.cursor.line);
        self.ensure_visible();
        true
    }

    /// 前向删除。返回是否真的删除了内容——文档末尾且无选区时是静默
    /// no-op，应用层须以返回值判定置脏/自动保存，不得把空操作当编辑。
    pub fn delete_forward(&mut self) -> bool {
        self.clear_vertical_goal(); // 第 73 轮 ⑯：编辑 = 非竖向操作，清 goal
        if self.delete_selection() {
            return true;
        }
        let offset = self.doc.line_to_char(self.cursor.line) + self.cursor.col;
        if offset >= self.doc.text_len() {
            return false;
        }
        // 向前 Delete 若删掉的正是栈顶那个自动闭括号，标记必须同步弹出；
        // 否则紧邻其后的用户既有同字符会被下一次打字误当成本功能补的而跳过。
        let removed_auto_closer = self.auto_closers.last().copied() == self.char_at(offset);
        // 第 60 轮：光标已在行尾（显示口径）= 将删掉换行单元并下一行进来
        let merges_down = self.cursor.col >= self.line_display_len(self.cursor.line);
        self.snapshot();
        // P9：行尾 Delete 同样按 EOL 单元处理，一下删掉整个 `\r\n`
        let end = offset + 1 + usize::from(self.is_crlf_at(offset));
        self.doc.remove_range(offset, end);
        if removed_auto_closer {
            self.auto_closers.pop();
        }
        if merges_down {
            // 幸存行 = 当前行，被吞行 = 下一行（文档末尾的孤立换行也适用：
            // 幻影行消失，并集与平移都是无害 no-op）
            self.remap_merge_pair(self.cursor.line, self.cursor.line + 1);
        }
        // O-5：受影响行 = 下一行并入后的当前行，与下面同一段区间
        let merged = self.cursor.line;
        self.invalidate_highlight_span(offset, Some((merged, merged)));
        // P13：下一行并入当前行，合并结果可能更宽
        self.raise_max_line_cols(merged..=merged);
        self.ensure_visible();
        true
    }

    /// 下发不可见字符标记开关（设置保存/建页时调用）。
    pub fn set_invisibles(&mut self, whitespace: bool, line_endings: bool) {
        self.show_whitespace = whitespace;
        self.show_line_endings = line_endings;
    }

    /// P132：下发缩进参考线开关（设置保存/建页时调用，仅影响绘制）。
    pub fn set_indent_guides(&mut self, on: bool) {
        self.indent_guides = on;
    }

    /// P132：下发右缘标尺列（0 = 关，设置保存/建页时调用，仅影响绘制）。
    pub fn set_edge_column(&mut self, col: u32) {
        self.edge_column = col;
    }

    /// M2/I2：下发本页生效的缩进宽度与 Tab 形态（应用层建页/改设置时调用）。
    /// 只更新页面消费的生效值，不碰正文、脏态、选区、撤销栈，也不动缓存——
    /// I2 的范围只到编辑语义，渲染几何归 I3；宽度钳到设置层的合法区间。
    pub(crate) fn set_tab_settings(
        &mut self,
        tab_width: usize,
        tab_behavior: editpad_core::settings::TabBehavior,
    ) {
        use editpad_core::settings::{MAX_TAB_WIDTH, MIN_TAB_WIDTH};
        let next_width = tab_width.clamp(MIN_TAB_WIDTH as usize, MAX_TAB_WIDTH as usize);
        let width_changed = next_width != self.tab_width;
        self.tab_width = next_width;
        self.tab_behavior = tab_behavior;
        if width_changed {
            // M2/I3：宽度属于**所有几何缓存的键**——注入给人映射的行布局、
            // shaping memo、横向最大列宽、折行索引/分摊游标全部作废后重建；
            // 仅形态变化只影响之后写什么空白，不触发几何失效。
            self.row_layouts.clear();
            self.row_layouts_font_size = 0.0;
            self.row_layouts_epoch = 0;
            self.max_row_width_px = 0.0;
            self.row_layout_memo.clear();
            self.clear_vertical_goal();
            self.recompute_max_line_cols();
            self.max_cols_stale = false;
            // 旧宽度下的分摊游标作废；首个 clamp_scroll 会经 ensure_synced
            // （tab_width 是同步键）整表重置并按新宽度逐段对账。
            self.wrap_sweep_next = 0;
            self.wrap_sweep_px = self.wrap_max_px();
            self.wrap.borrow_mut().after_edit(self.doc.line_count());
            self.ensure_visible();
        }
    }

    /// M2/I2：本页生效的制表位宽度（测试与编辑路径读同一字段）。
    pub(crate) fn page_tab_width(&self) -> usize {
        self.tab_width
    }

    /// M2/I2：本页生效的 Tab 形态。
    pub(crate) fn page_tab_behavior(&self) -> editpad_core::settings::TabBehavior {
        self.tab_behavior
    }

    /// M2/I2：向正文写入一档缩进时用的文本（**唯一来源**）：
    /// 自动/制表符形态是字面 `\t`，空格形态是生效宽度个空格。
    /// 手动 Tab、选区块缩进、列块 Tab 都走这一处；离屏出文档的转换命令
    /// 只借用宽度（见 `convert_tabs_spaces`），不改形态。
    pub(crate) fn manual_tab_text(&self) -> String {
        editpad_core::indent::manual_indent_unit(self.page_tab_behavior(), self.page_tab_width())
            .text()
    }

    /// P133：下发相对路径链接的解析基准（本页文件所在目录）。
    /// tab.path 变更的所有位点（装载/另存/改名/关闭）调用。
    pub fn set_base_dir(&mut self, dir: Option<std::path::PathBuf>) {
        self.base_dir = dir;
    }

    /// P133：在 (line, col) 处探测链接（列 = 行内字符索引，hit_test 同
    /// 口径）。路径存在性判定含 base_dir 回退（原样不存在时试「本页文件
    /// 所在目录 + 路径」，构建日志里的相对路径主要靠它）。返回
    /// `(c0, c1, target)`。
    pub(crate) fn resolve_link_at(
        &self,
        line: usize,
        col: usize,
    ) -> Option<(usize, usize, super::LinkTarget)> {
        let text = self.line_text(line);
        let base = self.base_dir.clone();
        let resolve = move |p: &str| -> Option<std::path::PathBuf> {
            let path = std::path::Path::new(p);
            if path.exists() {
                return Some(path.to_path_buf());
            }
            base.as_deref().and_then(|b| {
                let joined = b.join(p);
                joined.exists().then_some(joined)
            })
        };
        super::link_at(&text, col, &resolve)
    }

    /// 光标的全文字符偏移（第 69 轮状态栏「位置」用，1 起显示由调用方
    /// +1）。列即行内字符索引，无宽字符折算——与查找偏移同口径。
    pub fn cursor_offset(&self) -> usize {
        self.doc.line_to_char(self.cursor.line) + self.cursor.col
    }

    /// 当前选区的显示字符数（None = 无选区/零宽）。口径与查找命中的
    /// `len_chars` 一致：行尾 `\r\n` 计 1、每跨一行计 1——可直接与
    /// 「字符数」相加对账。
    ///
    /// 跨行计数是 O(选区行数)，而状态栏每帧都会查询：经偏移对键控缓存
    /// （sel_span_cache，同一失效汇点），锚点/光标不动时命中帧零开销。
    pub fn selection_display_len(&self) -> Option<usize> {
        let (s, e) = self.ordered_selection()?;
        let key = (
            self.doc.line_to_char(s.line) + s.col,
            self.doc.line_to_char(e.line) + e.col,
        );
        if let Some(hit) = self.sel_span_cache.borrow().as_ref() {
            if hit.0 == key {
                return hit.1;
            }
        }
        let span: Option<usize> = if s.line == e.line {
            Some(e.col.saturating_sub(s.col))
        } else if s.line < self.doc.line_count() && e.line < self.doc.line_count() {
            // 首行余部 + 其换行占 1；中间各行 disp+1；末行前缀 e.col
            let mut n =
                self.line_display_len(s.line) - s.col.min(self.line_display_len(s.line)) + 1;
            for l in (s.line + 1)..e.line {
                n += self.line_display_len(l) + 1;
            }
            Some(n + e.col)
        } else {
            None
        };
        *self.sel_span_cache.borrow_mut() = Some((key, span));
        span
    }

    /// F5：在光标处插入当前本地日期时间（记事本同款）。
    /// 格式 `YYYY-MM-DD HH:MM`（24 小时制）；本地时区不可得时降级 UTC
    /// 并在状态栏提示（time 的 now_local 在极端环境可能 Err）。
    /// 返回插入的时间戳文本（应用层状态栏反馈用）。
    pub fn insert_date_time(&mut self) -> String {
        let stamp = local_datetime_stamp();
        self.insert_str(&stamp);
        stamp
    }

    /// 跨行选区被替换/删除后**净消失几行**（P269）——`insert_str` 与
    /// `delete_selection` 两处共用这一份，旧形状是两份手写副本各自带同一个错。
    ///
    /// 答案是 `e.line - s.line`，**与末点落在第几列无关**：选区总是把
    /// `s.line ..= e.line` 并成一条结果行，n 行并 1 行就少 n-1 行 = `e.line - s.line`。
    /// 末点在下一行行首（`e.col == 0`）时该行的**内容**确实没被吃掉，但它前面
    /// 那个换行被吃掉了 ⇒ 它在编号里照样消失一格。实测 `"r0\nr1\nr2\nr3\nr4\n"`
    /// 选 `(1,0)→(3,0)` 删 `[3,9)`：5 行（含幻影末行）变 3 行，净少 **2** 行；
    /// 旧写法在此多减一个 1 只报 1 行，于是**其下所有书签少上移一行**——
    /// 琥珀圆点、滚动条刻度、`BookmarkNext` 目标、以及「删除带书签的行」
    /// 全部跟着指到错的行上（最后那条还会删错行）。
    /// 旁边那句"末点在行首时该行不算触及"是 `touched_lines` 的口径，
    /// 说的是**哪几行的内容被碰过**，与"行数少了几格"不是同一个问题。
    pub(crate) fn vanished_lines(s: CursorPos, e: CursorPos) -> usize {
        e.line - s.line
    }

    /// 有选区时删除之（含快照）；返回是否发生了删除。零宽选区仅清除标记。
    pub(crate) fn delete_selection(&mut self) -> bool {
        if self.selected_text().is_some() {
            // 第 60 轮：跨行选区删除 = 多行并一行——先记 (起点行, 起点列>0,
            // 终点行, 消失行数)，删除后按精化规则再映射书签（同 insert_str）
            let span = self.ordered_selection().and_then(|(s, e)| {
                (e.line > s.line).then(|| {
                    let vanished = Self::vanished_lines(s, e);
                    (s.line, s.col > 0, e.line, vanished)
                })
            });
            self.snapshot();
            if let Some((start, end)) = self.selection_offsets() {
                self.doc.remove_range(start, end);
                let line = self.doc.char_to_line(start);
                let col = start - self.doc.line_to_char(line);
                self.cursor = CursorPos { line, col };
                // O-5：跨行选区删除后首尾并成一行，受影响行就是那一行
                let joined = self.cursor.line;
                self.invalidate_highlight_span(start, Some((joined, joined)));
                // P13：跨行删除后首尾两行拼成一行的宽度可能变化
                self.raise_max_line_cols(joined..=joined);
                if let Some((sa, keeps, eb, van)) = span {
                    self.remap_replaced_span(sa, keeps, eb, van);
                }
            }
            self.anchor = None;
            self.ensure_visible();
            true
        } else {
            self.anchor = None;
            false
        }
    }

    /// 输入法预编辑事件：仅持有焦点时消费（存串并返回 true 供控件捕获），
    /// 否则放行给真正持有焦点的控件（如查找框）。
    pub fn ime_preedit(&mut self, content: String) -> bool {
        if !self.focused {
            return false;
        }
        self.preedit = if content.is_empty() {
            None
        } else {
            Some(content)
        };
        true
    }

    /// 输入法上屏事件：仅持有焦点时消费。文本的真正插入由应用层
    /// `Message::Edit` 统一分发（获得加载期守卫与撤销/置脏语义）。
    pub fn ime_commit(&mut self, text: &str) -> ImeCommit {
        if !self.focused {
            return ImeCommit::Ignored;
        }
        self.preedit = None;
        ImeCommit::Consumed((!text.is_empty()).then(|| text.to_owned()))
    }
}
