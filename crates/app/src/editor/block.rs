use super::*;

/// 行块重建时要不要在末尾补回一个主导行尾——**全仓唯一判据**。
///
/// 两条相反的规定，缺一不可：
/// 1. 判据得看「被替换掉的区域自身是否以换行单元收尾」，而不是「区域末址是否
///    等于文档长度」：文档以换行收尾时**末真实行**的 `re == text_len`，而它被
///    换掉的文本里明明带着行尾，旧判据在此不补 ⇒ 移动/清理末行吃掉文档末尾
///    换行（存盘少一个换行，`len_lines` 少一行，行号与滚动条当场对不上屏幕）。
/// 2. 但**幻影末行**已进重建列表时绝不能再补：那一行正文为空，`lines.join(nl)`
///    本身就以行尾收尾，补第二次就凭空多出一个空行。无选区的整篇清理走的正是
///    `b == count-1` 这条含幻影行的形状（实测 `trim_touched_lines` 曾由第 1 条
///    单独放开而把 `"a  \nb  \n"` 清成 `"a\nb\n\n"`）。
///
/// 与本文件 [`EditorCore::collect_line_block`] 里 `phantom_tail` + `nl_tail`
/// 那一对判据（第 64 轮「勘误第二半」）同口径，P80 勘误
/// （`duplicate_current_lines`）是同族第三处；`move_current_lines` 与
/// `trim_touched_lines` 是漏抄的两份副本，现收成一处防第五份。
/// 偏移 `at` **前面**那个字符是否构成一个行界。行界全集见
/// [`editpad_core::is_line_break`]（定案 R-11／R-22）——本文件曾手写过
/// `"\n" | "\r"` 的两字符子集共 6 处，而异体行界（VT/FF/NEL/LS/PS）在 ropey 里
/// 同样切行，于是那类文档上"块顶到文档尾"被读成"块没到文档尾"：
/// 补回的那一个行尾没了、幻影末行被当真内容搬走、行数与滚动条当场对不上。
/// P462 把 6 处一起收到这里，判据只许问这一处。
fn char_before_is_line_break(doc: &Document, at: usize) -> bool {
    at > 0
        && doc
            .slice_text(at - 1, at)
            .chars()
            .next()
            .is_some_and(editpad_core::is_line_break)
}

/// 行尾的**行界单元**（全集，CRLF 整体算一个单元）；没有行尾返回空串。
///
/// 与 [`char_before_is_line_break`] 同一份行界判据（唯一剥行尾实现
/// [`editpad_core::trim_line_breaks`]）。围栏改写必须原字节保留开栏行自己的
/// 行尾：旧写法只认 CRLF/LF/CR，异体行界（VT/FF/NEL/LS/PS）上 `eol_len=0`
/// ⇒ 改语言时把行尾吞掉、开栏与下一行代码粘成一行；无围栏包裹时则会把
/// 异体行界文档里的围栏强行写成 LF。
fn line_break_suffix(line: &str) -> &str {
    let body = editpad_core::trim_line_breaks(line);
    &line[body.len()..]
}

fn block_rebuild_needs_tail_nl(doc: &Document, rs: usize, re: usize, last: usize) -> bool {
    let phantom_included = last + 1 == doc.line_count() && doc.line_len_chars(last) == 0;
    !phantom_included && (re < doc.text_len() || (re > rs && char_before_is_line_break(doc, re)))
}

impl EditorCore {
    /// 光标/选区触及的行范围（含首尾）。选区末点落在某行行首（col 0）时
    /// 该行不算触及——视觉上选区没有盖到它的任何字符。
    pub(crate) fn touched_lines(&self) -> (usize, usize) {
        match self.ordered_selection() {
            Some((start, end)) => {
                let last = if end.col == 0 && end.line > start.line {
                    end.line - 1
                } else {
                    end.line
                };
                (start.line, last)
            }
            None => (self.cursor.line, self.cursor.line),
        }
    }

    /// 删除光标/选区触及的所有整行（含各自行尾）。返回是否发生删除。
    ///
    /// 边界口径：
    /// - 整个文档只剩一个空行时无事可做；
    /// - 光标停在文末空行（尾随换行产生的幻影行）时退化为吃掉其前面的
    ///   换行单元（`\r\n` 整体），与主流编辑器的 Ctrl+L 手感一致；
    /// - 删除文档末尾若干行后若还剩前文，末尾换行随块一并回收。
    pub fn delete_current_lines(&mut self) -> bool {
        let count = self.doc.line_count();
        let (a, b) = self.touched_lines();
        let start = self.doc.line_to_char(a);
        let end = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            self.doc.text_len()
        };
        let (start, end, removed_rows) = if start == end {
            if a == 0 {
                return false; // 唯一内容为空：无可删
            }
            // 幻影末行：改为移除前一行行尾的换行单元（\r\n 整体或 \n）。
            // start ≥ 1 恒成立（前面至少有一个换行才轮得到空行）；start == 1
            // 时前面只有这 1 字节、必非 CRLF——须先判 start ≥ 2 再回看 2 字节，
            // 否则文档恰为一个换行符且光标在幻影行时 usize 下溢崩溃。
            let crlf = start >= 2 && self.doc.slice_text(start - 2, start) == "\r\n";
            let s = start - usize::from(crlf) - 1;
            (s, start, 1)
        } else {
            (start, end, b - a + 1)
        };
        self.snapshot();
        self.doc.remove_range(start, end);
        // 第 60 轮：书签随行消失/上移（幻影分支恒移除 1 行——空壳随其
        // 换行单元一起消失；常规分支移除触及块 b-a+1 行）
        self.remap_removed_rows(a, removed_rows);
        let at = start.min(self.doc.text_len());
        let line = self.doc.char_to_line(at);
        let col = at - self.doc.line_to_char(line);
        self.cursor = CursorPos { line, col };
        self.anchor = None;
        self.invalidate_highlight_from(start);
        // 行结构整体变化，列高水位可能过估——交惰性收敛（P45/P13 同口径）
        self.max_cols_stale = true;
        self.ensure_visible();
        true
    }

    /// 在触及块的正下方复制一份相同内容，光标落到副本首行。返回是否复制。
    pub fn duplicate_current_lines(&mut self) -> bool {
        let count = self.doc.line_count();
        let (a, b) = self.touched_lines();
        let start = self.doc.line_to_char(a);
        let end = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            self.doc.text_len()
        };
        let text = self.doc.slice_text(start, end);
        if text.is_empty() {
            return false; // 空文档 / 幻影末行无内容可复制
        }
        self.snapshot();
        let nl = self.doc.line_ending().newline();
        // 尾部块本身不带行尾时先补一个主导行尾再插到文档末，
        // 保证副本独立成行而不是拼在原块后面。
        // P80 勘误（第 60 轮书签测试揪出的既有缺陷）：判定依据应为
        // 「块文本是否已带行尾单元」，而非 end < len——文档以换行收尾时
        // 末真实行的块文本自带行尾但 end == len，旧条件误补行尾，
        // 副本前凭空多出一个空行。
        let ins = if text.ends_with(editpad_core::is_line_break) {
            text
        } else {
            format!("{nl}{text}")
        };
        self.doc.insert(end, &ins);
        self.invalidate_highlight_from(end);
        self.max_cols_stale = true;
        // 第 60 轮：块副本插入 b-a+1 行，原块之后的书签整体下推；
        // 副本本身不带书签（主流编辑器同口径——书签标的是旧行）
        self.remap_shift_below(b, (b - a + 1) as isize);
        self.anchor = None;
        // 插入点恒为第 b+1 行行首（块内已有行尾 / 已补行尾）
        self.cursor = CursorPos {
            line: b + 1,
            col: 0,
        };
        self.ensure_visible();
        true
    }

    /// 上移/下移光标触及的行块（与相邻行整体换位）。已在边界时不动并返回
    /// false（不产生快照）。多行选区整块旋转、内部相对次序保持。
    pub fn move_current_lines(&mut self, up: bool) -> bool {
        let count = self.doc.line_count();
        let (a, b) = self.touched_lines();
        let (first, last) = if up {
            if a == 0 {
                return false;
            }
            (a - 1, b)
        } else {
            if b + 1 >= count {
                return false;
            }
            (a, b + 1)
        };
        // 先按当前行的长度兜一次底（真正的落点钳制在文档重建之后，见下方
        // `landing_line`——落点行换进来的是别的内容，此刻还无从知道它的长度）
        let keep_col = self
            .cursor
            .col
            .min(self.doc.line_len_chars(self.cursor.line));
        let rs = self.doc.line_to_char(first);
        let re = if last + 1 < count {
            self.doc.line_to_char(last + 1)
        } else {
            self.doc.text_len()
        };
        // 区域内各行内容按方向旋转一行后以主导行尾重建；原区域以行尾
        // 结尾则重建串同样收尾（文档末行无行尾的形态保持）。
        // 混合行尾经此归一到主导行尾——与 P9「编辑不产生混合行尾」同哲学。
        // 第 59 轮起经共用助手剥行尾（口径：`\r\n`/`\n`/孤立 `\r` 皆换行）。
        let mut lines: Vec<String> = (first..=last)
            .map(|i| self.line_body_without_eol(i))
            .collect();
        if up {
            lines.rotate_left(1);
        } else {
            lines.rotate_right(1);
        }
        let nl = self.doc.line_ending().newline();
        let mut rebuilt = lines.join(nl);
        if block_rebuild_needs_tail_nl(&self.doc, rs, re, last) {
            rebuilt.push_str(nl);
        }
        self.snapshot();
        self.doc.remove_range(rs, re);
        self.doc.insert(rs, &rebuilt);
        self.invalidate_highlight_from(rs);
        self.max_cols_stale = true;
        // 第 60 轮：块内轮转的书签跟随——上移时相邻上行换入块尾、块内
        // 各上移一位；下移对称（相邻下行换入块头、块内各下移一位）
        let (enter_from, enter_to, inner) = if up {
            (a - 1, b, -1i64)
        } else {
            (b + 1, a, 1i64)
        };
        self.bookmarks = self
            .bookmarks
            .iter()
            .map(|&l| {
                if l == enter_from {
                    enter_to
                } else if l >= a && l <= b {
                    (l as i64 + inner) as usize
                } else {
                    l
                }
            })
            .collect();
        self.anchor = None;
        // 落点行换进来的是**另一行**的内容，列必须钳到它（换位后）的显示长度：
        // 只钳「光标原行」的长度会让列悬空（多行选区且光标在块首行时必然发生），
        // 下一次编辑喂给 ropey 的偏移就越出文本长度
        let landing_line = if up { a - 1 } else { b + 1 };
        self.cursor = CursorPos {
            line: landing_line,
            col: keep_col.min(self.line_display_len(landing_line)),
        };
        self.ensure_visible();
        true
    }

    /// 大小写转换：有选区只转选区字符，无选区转整个文档。返回是否改动。
    ///
    /// - Unicode 全量映射（`str::to_uppercase/to_lowercase`）：`ß→SS`、
    ///   `ﬁ→FI` 一类映射会改变字符数——区域整体重写，光标/选区按新偏移
    ///   重建（有选区时转换结果保持选中，便于连续操作）；
    /// - 换行符不在大小写映射表里：行数与主导行尾元数据恒不变；
    /// - 幂等保护：内容无可转换字符（纯数字/CJK/空白）时不动、不产快照。
    pub fn convert_case(&mut self, kind: CaseKind) -> bool {
        let (start, end) = match self.selection_offsets() {
            Some((s, e)) if s < e => (s, e),
            _ => (0, self.doc.text_len()),
        };
        if start >= end {
            return false;
        }
        let src = self.doc.slice_text(start, end);
        let out = match kind {
            CaseKind::Upper => src.to_uppercase(),
            CaseKind::Lower => src.to_lowercase(),
            CaseKind::Title => to_title_case(&src),
        };
        if out == src {
            return false; // 无可转换内容：no-op 不产生撤销快照
        }
        let had_selection = self.has_selection();
        // 行号在换行结构不变的前提下保持；列钳到行长防越界
        let keep = self.cursor;
        self.snapshot();
        self.doc.remove_range(start, end);
        self.doc.insert(start, &out);
        self.invalidate_highlight_from(start);
        // ß→SS 一类长度变化让列高水位可能过估——交惰性收敛（P45 口径）
        self.max_cols_stale = true;
        if had_selection {
            // 新文本整体重新选中：起止偏移换算回行列（end 可等于 text_len）
            let end_off = start + out.chars().count();
            let sl = self.doc.char_to_line(start);
            let sc = start - self.doc.line_to_char(sl);
            let el = self.doc.char_to_line(end_off.min(self.doc.text_len()));
            let ec = end_off.min(self.doc.text_len()) - self.doc.line_to_char(el);
            self.anchor = Some(CursorPos { line: sl, col: sc });
            self.cursor = CursorPos { line: el, col: ec };
        } else {
            self.anchor = None;
            self.cursor = CursorPos {
                col: keep.col.min(self.line_display_len(keep.line)),
                ..keep
            };
        }
        self.ensure_visible();
        true
    }

    /// P398：全角/半角互转（有选区只转选区，无选区转整份）。返回是否改动。
    ///
    /// - 映射逐字 1:1（ASCII 可见字符 ↔ 全角对应区；U+3000 → 空格也是 1:1），
    ///   所以行数、列号、书签都不会漂移——选区与光标保留在原偏移即可；
    /// - 空白（空格 / 制表符 / 行界）不动：转全角不改缩进；
    /// - 幂等保护：没有可转换字符时不动、不产快照。
    pub fn convert_width(&mut self, dir: editpad_core::toolkit::Width) -> bool {
        let (start, end) = match self.selection_offsets() {
            Some((s, e)) if s < e => (s, e),
            _ => (0, self.doc.text_len()),
        };
        if start >= end {
            return false;
        }
        let src = self.doc.slice_text(start, end);
        let out = editpad_core::toolkit::convert_width(&src, dir);
        if out == src {
            return false;
        }
        self.snapshot();
        self.doc.remove_range(start, end);
        self.doc.insert(start, &out);
        self.invalidate_highlight_from(start);
        // 1:1 映射 ⇒ 行号/列高水位都不必重算；选区与光标偏移原样有效。
        self.ensure_visible();
        true
    }

    /// P399：中英文之间补空格（见 core 的 space_cjk_latin）。
    pub fn space_cjk_latin(&mut self) -> bool {
        self.transform_region(editpad_core::cjk::space_cjk_latin)
    }

    /// P399：左侧紧邻中文的半角标点转全角（见 core 的 normalize_cjk_punctuation）。
    pub fn normalize_cjk_punctuation(&mut self) -> bool {
        self.transform_region(editpad_core::cjk::normalize_cjk_punctuation)
    }

    /// 第 401 轮：按分隔符对齐（见 core 的 align 模块）。
    ///
    /// 有选区只作用选区、无选区作用整份。对齐只增删行内的空格：行数不变，
    /// 行界逐字节保留。没找到分隔符或结果与原文相同时**不动、不产快照**，
    /// 由调用方按 AlignSkip 给状态栏回声。
    pub fn align_columns(&mut self) -> Result<(), editpad_core::align::AlignSkip> {
        let Some((start, end)) = self.transformable_region() else {
            return Err(editpad_core::align::AlignSkip::NoDelimiter);
        };
        let src = self.doc.slice_text(start, end);
        let out = editpad_core::align::align_block(&src)?;
        self.replace_region(start, end, &out);
        Ok(())
    }

    /// 第 404 轮：显式分隔符的对齐（逗号/分号/制表符）。与自动入口共用切列与
    /// 排版，只是不猜分隔符——散文被误排的风险由用户自己点名来消。
    pub fn align_columns_with(
        &mut self,
        delim: char,
    ) -> Result<(), editpad_core::align::AlignSkip> {
        let Some((start, end)) = self.transformable_region() else {
            return Err(editpad_core::align::AlignSkip::NoDelimiter);
        };
        let src = self.doc.slice_text(start, end);
        let out = editpad_core::align::align_columns_block(&src, delim)?;
        self.replace_region(start, end, &out);
        Ok(())
    }

    /// 第 403 轮：把选区（无选区＝整份）当分隔符文本，转成 Markdown 表格。
    ///
    /// 判据全在 core 的 md_table 里；这里只负责作用域与落点。已经是表格或
    /// 找不到分隔符时不动、不产快照，由调用方按 TableSkip 给状态栏回声。
    pub fn convert_to_markdown_table(&mut self) -> Result<(), editpad_core::md_table::TableSkip> {
        let Some((start, end)) = self.transformable_region() else {
            return Err(editpad_core::md_table::TableSkip::NoDelimiter);
        };
        let src = self.doc.slice_text(start, end);
        let (out, line_map) = editpad_core::md_table::to_markdown_table_with_map(
            &src,
            editpad_core::md_table::MdAlign::Left,
        )?;
        self.replace_region_mapped(start, end, &out, &line_map);
        Ok(())
    }

    /// 第 404 轮：转表格时指定列对齐意图（居中/右对齐）。
    pub fn convert_to_markdown_table_aligned(
        &mut self,
        align: editpad_core::md_table::MdAlign,
    ) -> Result<(), editpad_core::md_table::TableSkip> {
        let Some((start, end)) = self.transformable_region() else {
            return Err(editpad_core::md_table::TableSkip::NoDelimiter);
        };
        let src = self.doc.slice_text(start, end);
        let (out, line_map) = editpad_core::md_table::to_markdown_table_with_map(&src, align)?;
        self.replace_region_mapped(start, end, &out, &line_map);
        Ok(())
    }

    /// 第 404 轮：把选中的 Markdown 表格导出成分隔符文本（CSV/TSV）。
    pub fn table_to_delimited(
        &mut self,
        delim: char,
    ) -> Result<(), editpad_core::md_table::ExportSkip> {
        let Some((start, end)) = self.transformable_region() else {
            return Err(editpad_core::md_table::ExportSkip::NotTable);
        };
        let src = self.doc.slice_text(start, end);
        let (out, line_map) = editpad_core::md_table::table_to_delimited_with_map(&src, delim)?;
        self.replace_region_mapped(start, end, &out, &line_map);
        Ok(())
    }

    /// 选区或整份的纯文本改写（P399 的中文排版两件共用）。
    ///
    /// 两个变换都会改变长度（补空格、标点变宽字形），所以有选区时把终点按
    /// 新文本重算（与 convert_case 一致）；内容没变则 no-op、不产快照。
    fn transform_region(&mut self, f: fn(&str) -> String) -> bool {
        let Some((start, end)) = self.transformable_region() else {
            return false;
        };
        let src = self.doc.slice_text(start, end);
        let out = f(&src);
        if out == src {
            return false;
        }
        self.replace_region(start, end, &out);
        true
    }

    /// 纯文本改写的作用区间：有选区＝选区，无选区＝整份（空文档＝None）。
    fn transformable_region(&self) -> Option<(usize, usize)> {
        match self.selection_offsets() {
            Some((s, e)) if s < e => Some((s, e)),
            _ if self.doc.text_len() > 0 => Some((0, self.doc.text_len())),
            _ => None,
        }
    }

    /// 把 [start, end) 换成 out 的唯一落点（transform 家族共用）：快照、重铺高亮、
    /// 列高水位失效、选区/光标归位、可见区收敛。
    ///
    /// 有选区时把范围整体重新选中（终点按新文本长度重算，与 convert_case 一致）；
    /// 无选区时保留光标行、列按该行显示长度钳住。
    fn replace_region(&mut self, start: usize, end: usize, out: &str) {
        self.replace_region_impl(start, end, out, None);
    }

    /// 行结构会改变的变换（CSV ↔ Markdown 表格）走这一支：`line_map[i]` 给出
    /// 被替换区域第 i 个旧行在输出里的新局部行号，`None` 表示该旧行消失；
    /// 区域之后的书签随文档净增减行数平移。仍由 [`Self::replace_region_impl`]
    /// 统一快照、写回与归位。
    fn replace_region_mapped(
        &mut self,
        start: usize,
        end: usize,
        out: &str,
        line_map: &[Option<usize>],
    ) {
        self.replace_region_impl(start, end, out, Some(line_map));
    }

    fn replace_region_impl(
        &mut self,
        start: usize,
        end: usize,
        out: &str,
        line_map: Option<&[Option<usize>]>,
    ) {
        let old_line_count = self.doc.line_count();
        let start_line = self.doc.char_to_line(start);
        let end_line = if end > start {
            self.doc.char_to_line(end - 1)
        } else {
            start_line
        };
        let had_selection = self.has_selection();
        let keep = self.cursor;
        self.snapshot();
        self.doc.remove_range(start, end);
        self.doc.insert(start, out);
        if let Some(line_map) = line_map {
            let old_span = end_line - start_line + 1;
            debug_assert_eq!(
                line_map.len(),
                old_span,
                "core 逐行映射必须覆盖整个被替换区域"
            );
            let delta = self.doc.line_count() as isize - old_line_count as isize;
            let mut moved = BTreeSet::new();
            for &bookmark in &self.bookmarks {
                if bookmark < start_line {
                    moved.insert(bookmark);
                } else if bookmark <= end_line {
                    // 区域内：按行的真实去向（空行与分隔行已消失 ⇒ 丢弃）。
                    if let Some(Some(rel)) = line_map.get(bookmark - start_line) {
                        moved.insert(start_line + rel);
                    }
                } else if let Ok(shifted) = usize::try_from(bookmark as isize + delta) {
                    // 区域之后：整块内容增删多少行就平移多少行。
                    moved.insert(shifted);
                }
            }
            self.bookmarks = moved;
        }
        self.invalidate_highlight_from(start);
        // 长度可能变（补空格是加长、标点同宽）：列高水位交惰性收敛（P45 口径）
        self.max_cols_stale = true;
        if had_selection {
            let end_off = (start + out.chars().count()).min(self.doc.text_len());
            let sl = self.doc.char_to_line(start);
            let sc = start - self.doc.line_to_char(sl);
            let el = self.doc.char_to_line(end_off);
            let ec = end_off - self.doc.line_to_char(el);
            self.anchor = Some(CursorPos { line: sl, col: sc });
            self.cursor = CursorPos { line: el, col: ec };
        } else {
            self.anchor = None;
            self.cursor = CursorPos {
                col: keep.col.min(self.line_display_len(keep.line)),
                ..keep
            };
        }
        self.ensure_visible();
    }

    /// 去除行首/行尾空白：有选区只清触及行，无选区清全文档。返回是否改动。
    ///
    /// - 空白口径 = `char::is_whitespace`（Unicode White_Space：半角/全角
    ///   空格、Tab、NBSP 等都算），行尾判定先剥换行单元再 trim；
    /// - 与 P73 行操作同哲学：触及块按主导行尾重建，不产生混合行尾；
    ///   文档末行无行尾的形态保持；
    /// - 无任何行需要清理时不动、不产快照（幂等 no-op）。
    pub fn trim_touched_lines(&mut self, mode: TrimMode) -> bool {
        let count = self.doc.line_count();
        let (a, b) = if self.has_selection() {
            self.touched_lines()
        } else {
            (0, count.saturating_sub(1))
        };
        let rs = self.doc.line_to_char(a);
        let re = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            self.doc.text_len()
        };
        let mut changed = false;
        let mut lines: Vec<String> = Vec::with_capacity(b - a + 1);
        for i in a..=b {
            // 第 59 轮起经共用助手剥行尾（ropey 口径：`\r\n`/`\n`/孤立
            // `\r` 皆换行单元，与 P73 原实现一致）
            let s = self.line_body_without_eol(i);
            let t = match mode {
                TrimMode::Leading => s.trim_start(),
                TrimMode::Trailing => s.trim_end(),
                TrimMode::Both => s.trim(),
            };
            // trim 只删前后缀，字节数相同即内容未变
            changed |= t.len() != s.len();
            lines.push(t.to_owned());
        }
        if !changed {
            return false;
        }
        // 列钳到清理后的行长（本行可能被削短），**行号一律不动**：这一支增不了
        // 也减不了行，而选区尾落在某行行首时 `touched_lines` 故意不含那一行
        // （那一行正文一个字符都没被选到），旧写法那句 `clamp(a, b)` 恰好把光标
        // 从那种行拽进范围末行——用户下一次打字落进了他没指着的那一行。
        // 需要同款钳制的是会改行数的写回路径（`apply_line_block`），不是这里。
        let keep_line = self.cursor.line;
        let keep_col = self.cursor.col;
        self.snapshot();
        let nl = self.doc.line_ending().newline();
        let mut rebuilt = lines.join(nl);
        if block_rebuild_needs_tail_nl(&self.doc, rs, re, b) {
            rebuilt.push_str(nl); // 区域自带行尾就得补回，除非重建列表已含幻影末行
        }
        self.doc.remove_range(rs, re);
        self.doc.insert(rs, &rebuilt);
        self.invalidate_highlight_from(rs);
        self.max_cols_stale = true;
        self.anchor = None;
        self.cursor = CursorPos {
            line: keep_line,
            col: keep_col.min(self.line_display_len(keep_line)),
        };
        self.ensure_visible();
        true
    }

    /// 取第 `i` 行正文：剥掉行尾换行单元。ropey 换行口径 = `\r\n`、`\n`、
    /// **孤立 `\r`** 三者皆是换行（第 59 轮实测钉死），故末尾的 `\r` 同样
    /// 属换行单元而非内容，必须剥除。
    /// P121 选区块缩进/反缩进（Tab / Shift+Tab）。
    ///
    /// - 有选区：触及行整块加/去一层缩进；无选区：加缩进 = 插入一个
    ///   制表符（原 Tab 语义不变），反缩进 = 当前行去一层；
    /// - 列块态：作用范围＝**块跨的行**，块在这次编辑后被收掉（幂等 no-op
    ///   时原样留着）；
    /// - M2/I2：缩进单位/反缩进宽度取本页生效的形态与宽度——「自动/制表符」
    ///   写一个 `\t`，「空格」写生效宽度个空格；反缩进：行首一个 `\t`，
    ///   否则至多剥**生效宽度**个行首空格
    ///   （不足一个制表位的零星空格一并收掉），行首无空白则该行不动；
    /// - 空行/纯空白行同样加缩进（整块可逆，反缩进原样剥回）；
    /// - 选区覆盖同一段文本：触及行的列按所在行的行首增减量平移
    ///   （列 0 恒保持列 0，光标/锚点各自平移）；行数不变 → 书签无需再映射；
    /// - 幻影末行不入块（与 [`Self::collect_line_block`] 同款排除）；
    /// - 幂等：无任何行发生改动时不产快照、返回 false。
    pub fn indent_touched_lines(&mut self, outdent: bool) -> bool {
        self.indent_touched_lines_step(outdent, None)
    }

    /// 同一台机器，但反缩进剥多少**可由调用方覆盖**（`None`＝本页生效宽度）。
    ///
    /// 存在的理由是一条自洽：`smart_indent` 开着时回车加的那一档跟着文档自己的步长，
    /// 反缩进若还按固定 4 格剥，2 格一档的文件里"加两格、退一次"会一次退掉四格
    /// （＝`docs/手测清单.md` 的 H8 那格，本轮从头测把它钉住了而不是留给眼睛）。
    ///
    /// M2/I2：`step` 只在自动形态的智能缩进分支由应用层传入（与回车同一把尺）；
    /// 显式形态、手动反缩进、多光标都按本页宽度。缩进文本始终来自
    /// [`Self::manual_tab_text`]，保证手动 Tab、选区/列块缩进与生产路径同源。
    pub fn indent_touched_lines_step(&mut self, outdent: bool, step: Option<usize>) -> bool {
        if self.has_multi() {
            return self.multi_indent_touched_lines(outdent, step);
        }
        let has_sel = self.has_selection();
        // 列块态：作用范围＝**块跨的那些行**。原先这里只问 `anchor`，而块与
        // 单选区互斥（`anchor` 恒 None）⇒ 同一族里加缩进那支（应用层转给
        // `insert_into_block`）作用整块，反缩进这一支却只作用主光标一行。
        let block_rows = self.active_block().map(|(r0, r1, ..)| (r0, r1));
        if block_rows.is_none() && !has_sel && !outdent {
            // 无选区 Tab：自动/制表符形态仍插字面 `\t`（旧语义），空格形态插
            // 生效宽度个空格。两种都走 insert_str（单快照、行尾/书签映射同源）。
            let unit = self.manual_tab_text();
            self.insert_str(&unit);
            return true;
        }
        let (a, b) = match block_rows {
            Some((r0, r1)) => (r0, r1),
            None if has_sel => self.touched_lines(),
            None => (self.cursor.line, self.cursor.line),
        };
        let count = self.doc.line_count();
        let len = self.doc.text_len();
        let start = self.doc.line_to_char(a);
        let end = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            len
        };
        // 块尾换行补回判定与幻影末行排除（collect_line_block 同口径：
        // 文档以换行收尾且块顶到文档尾时，末空壳行不入块）
        let nl_tail = end == len && len > start && self.last_char_is_line_break();
        let last = if nl_tail && b == count - 1 && b > a {
            b - 1
        } else {
            b
        };
        let bodies: Vec<String> = (a..=last).map(|i| self.line_body_without_eol(i)).collect();
        let mut new_bodies: Vec<String> = Vec::with_capacity(bodies.len());
        let mut deltas: Vec<isize> = Vec::with_capacity(bodies.len());
        let outdent_width = step.unwrap_or(self.tab_width);
        let indent_text = self.manual_tab_text();
        for body in &bodies {
            if outdent {
                let stripped = strip_one_indent_unit(body, outdent_width);
                // ⚠️ `deltas` 被下面的 `shifted` 当**字符列**增量消费，这里算的却是
                // **字节**差。两者相等的前提＝[`strip_one_indent_unit`] 只会吃掉 ASCII
                // 的 `\t` 与空格（一个字节＝一列）——该集合一旦放宽（例如把全角空格
                // U+3000 也当成缩进档），这一句必须同时改成按字符数，否则光标会按
                // 字节跑进正文里。前提由用例
                // `outdent_only_strips_ascii_indent_units_and_columns_move_by_chars` 钉住。
                deltas.push(stripped.len() as isize - body.len() as isize);
                new_bodies.push(stripped);
            } else {
                let mut nb = String::with_capacity(body.len() + indent_text.len());
                nb.push_str(&indent_text);
                nb.push_str(body);
                deltas.push(indent_text.chars().count() as isize);
                new_bodies.push(nb);
            }
        }
        if new_bodies == bodies {
            return false; // 幂等 no-op：反缩进无空白可收，不产快照
        }
        self.snapshot();
        let nl = self.doc.line_ending().newline();
        let mut rebuilt = new_bodies.join(nl);
        if end < len || nl_tail {
            rebuilt.push_str(nl);
        }
        self.doc.remove_range(start, end);
        self.doc.insert(start, &rebuilt);
        self.invalidate_highlight_from(start);
        // 行长可能增减——列高水位交惰性收敛（P45 口径）
        self.max_cols_stale = true;
        // 光标/锚点列随所在行的行首增量平移（列 0 恒保持列 0；反缩进时
        // 落在被剥空白内的列钳回 0）
        let shifted = |line: usize, col: usize| -> usize {
            if (a..=last).contains(&line) && col > 0 {
                let d = deltas[line - a];
                if d >= 0 {
                    col + d as usize
                } else {
                    col.saturating_sub((-d) as usize)
                }
            } else {
                col
            }
        };
        self.cursor.col = shifted(self.cursor.line, self.cursor.col);
        if let Some(anchor) = self.anchor.as_mut() {
            anchor.col = shifted(anchor.line, anchor.col);
        }
        // 块跟着这次结构变更一起收掉：剥掉行首空白之后，旧列号指向的是别的内容
        // （与 `insert_into_block` 那支「操作消费掉块」的口径一致）。上面那条
        // 幂等 no-op 早退不走这里 ⇒ 一行都没改时块原样留着（P351：没有后果的
        // 动作不该有状态后果）。
        if block_rows.is_some() {
            self.clear_block();
        }
        self.ensure_visible();
        true
    }

    /// M2/I2：多光标下的缩进 / 反缩进。全批共用**本页生效**的缩进单位与宽度，
    /// 单快照一次撤销；集合有选区或反缩进时按所有光标触及的行取并集做行级
    /// 改写，无选区的手动 Tab 仍等价于在每个光标处插入同一份缩进文本。
    ///
    /// 这是 B10「同步编辑只做行内」边界的窄扩展：只动**行首缩进空白**，不动
    /// 行内文字、不跨行拼接；列块与多光标本来就互斥，不在这里碰块态。
    fn multi_indent_touched_lines(&mut self, outdent: bool, step: Option<usize>) -> bool {
        let mut any_selection = self
            .cursor_selection_offsets(self.anchor, self.cursor)
            .is_some();
        if !any_selection {
            for ec in &self.extra_cursors {
                if self
                    .cursor_selection_offsets(ec.anchor, ec.cursor)
                    .is_some()
                {
                    any_selection = true;
                    break;
                }
            }
        }
        if !outdent && !any_selection {
            // 与单光标无选区 Tab 同口径：自动/制表符写一个 `\t`、空格写 W 个；
            // `multi_edit` 从后往前逐点应用，位置回填与单快照撤销都是现成的。
            let unit = self.manual_tab_text();
            return self
                .multi_edit(MultiEditKind::Insert(&unit))
                .unwrap_or(false);
        }

        // 每个光标（主 + 附加）触及的行范围：选区末点在某行行首时该行不算
        // 触及（与 `touched_lines` 同一口径）；无选区＝光标所在行。
        let mut lines: BTreeSet<usize> = BTreeSet::new();
        let mut add_touched = |anchor: Option<CursorPos>, cursor: CursorPos| {
            let (start, end) = match anchor {
                Some(a) if (a.line, a.col) <= (cursor.line, cursor.col) => (a, cursor),
                Some(a) => (cursor, a),
                None => (cursor, cursor),
            };
            let last = if end.col == 0 && end.line > start.line {
                end.line - 1
            } else {
                end.line
            };
            for line in start.line..=last {
                lines.insert(line);
            }
        };
        add_touched(self.anchor, self.cursor);
        for ec in &self.extra_cursors {
            add_touched(ec.anchor, ec.cursor);
        }
        // 文档以行界收尾时的幻影末行不参与缩进（与单光标 `nl_tail` 同口径）。
        if self.last_char_is_line_break() {
            lines.remove(&self.doc.line_count().saturating_sub(1));
        }
        if lines.is_empty() {
            return false;
        }

        let outdent_width = step.unwrap_or(self.tab_width);
        let indent_text = self.manual_tab_text();
        let indent_chars = indent_text.chars().count() as isize;
        // (行号, 插入文本, 删除字符数)——行号升序；应用时倒序，前面行的偏移
        // 不受后面改写影响（只动行首，行数不变，所以行号坐标始终有效）。
        let mut changes: Vec<(usize, String, usize)> = Vec::new();
        let mut deltas: HashMap<usize, isize> = HashMap::new();
        let mut min_start = usize::MAX;
        for &line in &lines {
            let start = self.doc.line_to_char(line);
            if outdent {
                let body = self.line_body_without_eol(line);
                let stripped = strip_one_indent_unit(&body, outdent_width);
                // `strip_one_indent_unit` 只吃 ASCII 的 `\t`/空格（一字节一字符），
                // 所以字节差就是列差，也不必为了计数把长行整行扫一遍。
                let removed = body.len().saturating_sub(stripped.len());
                if removed > 0 {
                    changes.push((line, String::new(), removed));
                    deltas.insert(line, -(removed as isize));
                    min_start = min_start.min(start);
                }
            } else {
                changes.push((line, indent_text.clone(), 0));
                deltas.insert(line, indent_chars);
                min_start = min_start.min(start);
            }
        }
        if changes.is_empty() {
            return false; // 全部行都无空白可剥＝幂等 no-op，不产快照
        }

        self.clear_vertical_goal();
        self.break_typing(); // 一次缩进/反缩进打断打字组，且清两份组状态
        self.snapshot(); // 全批一个快照＝一步撤销（抵消摘要在 undo/redo 对换）
        for (line, insert, removed) in changes.iter().rev() {
            let at = self.doc.line_to_char(*line);
            if *removed > 0 {
                self.doc.remove_range(at, at + *removed);
            }
            if !insert.is_empty() {
                self.doc.insert(at, insert);
            }
        }
        self.max_cols_stale = true;

        // 列随所在行的行首增量平移；列 0 保持 0，反缩进落在被剥空白内的列
        // 钳回 0（与单光标路径的 `shifted` 逐字同口径）。每个主/附加光标及其
        // 选区锚点都按各自所在行结算，不能让附加光标留在旧坐标系里。
        let shifted = |line: usize, col: usize| -> usize {
            if col == 0 {
                return 0;
            }
            match deltas.get(&line).copied().unwrap_or(0) {
                d if d >= 0 => col + d as usize,
                d => col.saturating_sub((-d) as usize),
            }
        };
        self.cursor = CursorPos {
            line: self.cursor.line,
            col: shifted(self.cursor.line, self.cursor.col),
        };
        if let Some(anchor) = self.anchor {
            self.anchor = Some(CursorPos {
                line: anchor.line,
                col: shifted(anchor.line, anchor.col),
            });
        }
        for ec in &mut self.extra_cursors {
            ec.cursor = CursorPos {
                line: ec.cursor.line,
                col: shifted(ec.cursor.line, ec.cursor.col),
            };
            if let Some(anchor) = ec.anchor {
                ec.anchor = Some(CursorPos {
                    line: anchor.line,
                    col: shifted(anchor.line, anchor.col),
                });
            }
        }
        self.sort_dedup_cursors();
        self.invalidate_highlight_from(min_start);
        self.ensure_visible();
        true
    }

    /// 一行的**内容**（不含行尾）。ropey 的 `line()` 把行尾一并带回，剥法复用
    /// core 那一份全集实现 [`editpad_core::trim_line_breaks`]（R-22）。
    ///
    /// 旧写法在这里手写「`\r\n` / `\n` / `\r` 三选一」，是同一判据的第二份抄本：
    /// VT/FF/NEL/LS/PS 结尾的行会把行界字符**留在正文里**回去，而调用方把返回值当
    /// 「一行的内容」用——合并行拼出双分隔符、复制命中行多带一个空行、拆行的
    /// no-op 比对恒不相等。行结构按 ropey（读侧全集）算，读出来的行内容必须同源。
    pub(crate) fn line_body_without_eol(&self, i: usize) -> String {
        editpad_core::trim_line_breaks(&self.doc.line_str(i)).to_owned()
    }

    /// 文档**最后一个字符**是否构成一个行界。判据与理由都在模块级的
    /// [`char_before_is_line_break`]，这里只是给 `self.doc` 的末尾偏移取一个读法。
    fn last_char_is_line_break(&self) -> bool {
        let len = self.doc.text_len();
        char_before_is_line_break(&self.doc, len)
    }

    pub(crate) fn collect_line_block(&self) -> LineBlock {
        let count = self.doc.line_count();
        let len = self.doc.text_len();
        let (a, b) = if self.has_selection() {
            self.touched_lines()
        } else {
            (0, count.saturating_sub(1))
        };
        let start = self.doc.line_to_char(a);
        let end = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            len
        };
        // 幻影末行检测：块到达文档末尾且原文以换行单元收尾（`\n` 或孤立
        // `\r`，ropey 口径两者皆换行）→ 最后一行是空壳。仅在块内还有
        // 更前面的行时才排除（a == b 时无从回退，交由调用方的「不足两行」
        // no-op 兜底，避免下溢）。
        // 第 64 轮勘误（🟠 既有缺陷）：补 b == count-1 守卫——幻影只可能
        // 是文档最后一行；此前凡块区域顶到文档尾就把 b 行当幻影剔除，
        // 「选中含末真实行、未含末尾换行后的空壳」的局部选区会把该行
        // 从重建内容里丢掉（排序/去重/注释切换共用此骨架，均受影响）。
        let phantom_tail =
            end == len && len > start && b == count - 1 && self.last_char_is_line_break();
        // 块尾换行补回判定与幻影排除解耦（第 64 轮勘误第二半）：只要块
        // 区域以换行单元收尾（含「选中真实末行、其行尾即文档末尾换行」），
        // 行数不变式重建就必须补回，否则丢尾随换行。
        let nl_tail = end == len && len > start && self.last_char_is_line_break();
        let last = if phantom_tail && b > a { b - 1 } else { b };
        let lines: Vec<String> = (a..=last).map(|i| self.line_body_without_eol(i)).collect();
        LineBlock {
            a,
            b,
            start,
            end,
            push_nl: end < len || nl_tail,
            lines,
        }
    }

    /// 用新内容替换收集时的块区域（排序/去重共用的写回路径）：按主导行尾
    /// 重建不产生混合行尾；块尾/文档末尾换行形态保持；光标行列钳回块内，
    /// 选区清空。调用前必须已确认内容确有变化（no-op 不产快照）。
    ///
    /// `map[rel]` = 块内原第 rel 行的新块内位置（None = 内容消失）——
    /// 先快照（携带重排前的书签集）再按映射搬迁书签，最后重写文档字节。
    pub(crate) fn apply_line_block(
        &mut self,
        blk: &LineBlock,
        lines: &[String],
        map: &[Option<usize>],
    ) {
        let keep_line = self.cursor.line.clamp(blk.a, blk.b);
        let keep_col = self.cursor.col;
        self.snapshot();
        // 第 60 轮：书签跟随行内容搬到新位置
        self.remap_block_mapping(blk.a, map);
        let nl = self.doc.line_ending().newline();
        let mut rebuilt = lines.join(nl);
        if blk.push_nl {
            rebuilt.push_str(nl);
        }
        self.doc.remove_range(blk.start, blk.end);
        self.doc.insert(blk.start, &rebuilt);
        self.invalidate_highlight_from(blk.start);
        // 行结构整体变化 + 行长可能增减——列高水位交惰性收敛（P45 口径）
        self.max_cols_stale = true;
        self.anchor = None;
        // 第 66 轮勘误：keep_line 还要收敛到**新行数域**——块被压缩
        // （删空行/合并）后旧光标行可能超出新行数（随机对拍当场抓住：
        // 全删空文档只剩 1 行而 keep_line 仍是旧的大行号）
        let keep_line = keep_line.min(self.doc.line_count() - 1);
        self.cursor = CursorPos {
            line: keep_line,
            col: keep_col.min(self.line_display_len(keep_line)),
        };
        self.ensure_visible();
    }

    /// [`Self::apply_line_block`] 的**不增不减行**那一档写回：整套记账照用，
    /// 事后把光标行号放回原处（列仍按新行长夹紧）。
    ///
    /// 为什么 [`Self::apply_line_block`] 里那句 `clamp(a, b)` 对这些动作是错的：
    /// 选区尾落在某行**行首**时 [`Self::touched_lines`] 故意不含那一行（那一行正文
    /// 一个字符都没被选到），而光标就停在那一行 ⇒ `clamp` 把光标从它自己那行拽进
    /// 块末，用户下一次打字落进了他没指着的那一行。第 354 轮给〔去行尾空白〕修掉了
    /// 这一条并写明「需要同款钳制的是会改行数的写回路径」，但**没查同族的另外三处**
    /// ——〔切换行注释〕〔Tab↔空格〕〔块注释〕同样一行都不增删，改前都还带着它
    /// （现量：`"a\nb\nc\n"` 上选区 `(0,0)→(2,0)`，按一次 Ctrl+Q 后光标从第 3 行
    /// 跳到第 2 行）。
    ///
    /// 前提＝调用方那个操作既不增行也不减行、且块内是恒等映射（`lines.len()`
    /// 等于块行数），所以行号放回原处一定还在文档行号域内。
    pub(crate) fn apply_line_block_same_line_count(&mut self, blk: &LineBlock, lines: &[String]) {
        let keep = self.cursor;
        let map: Vec<Option<usize>> = (0..lines.len()).map(Some).collect();
        self.apply_line_block(blk, lines, &map);
        self.cursor = CursorPos {
            line: keep.line,
            col: keep.col.min(self.line_display_len(keep.line)),
        };
        self.ensure_visible();
    }

    /// 行排序：有选区只排触及块，无选区排全文档。返回是否改动。
    ///
    /// - 比较口径 = UTF-8 字节序（码点序），大小写敏感、稳定排序；
    /// - 空白行是真实内容，正常参与排序（只有幻影末行除外，见
    ///   [`Self::collect_line_block`]）；
    /// - 已有序 / 块内不足两行时不动、不产快照（幂等 no-op）；
    /// - 书签跟随行内容走：按稳定排序的排列反演映射搬迁（第 60 轮）。
    pub fn sort_lines(&mut self, order: SortOrder) -> bool {
        let blk = self.collect_line_block();
        if blk.lines.len() <= 1 {
            return false; // 0/1 行无从排序
        }
        let n = blk.lines.len();
        // perm[new_rel] = old_rel（稳定排序）；反演成旧→新映射供书签搬迁
        let mut perm: Vec<usize> = (0..n).collect();
        match order {
            SortOrder::Ascending => perm.sort_by(|&i, &j| blk.lines[i].cmp(&blk.lines[j])),
            SortOrder::Descending => perm.sort_by(|&i, &j| blk.lines[j].cmp(&blk.lines[i])),
        }
        let mut map = vec![None; n];
        for (new_rel, &old_rel) in perm.iter().enumerate() {
            map[old_rel] = Some(new_rel);
        }
        let sorted: Vec<String> = perm.iter().map(|&i| blk.lines[i].clone()).collect();
        if sorted == blk.lines {
            return false; // 已有序：幂等 no-op 不产生撤销快照
        }
        self.apply_line_block(&blk, &sorted, &map);
        true
    }

    /// P124：行序反转（触及块/全文）。返回是否改动。回文块反转后与
    /// 原文相同 → 幂等 no-op 不产快照；书签按排列映射搬迁。
    pub fn reverse_lines(&mut self) -> bool {
        let blk = self.collect_line_block();
        let n = blk.lines.len();
        if n <= 1 {
            return false;
        }
        let mut map = vec![None; n];
        for (new_rel, old_rel) in (0..n).rev().enumerate() {
            map[old_rel] = Some(new_rel);
        }
        let reversed: Vec<String> = blk.lines.iter().rev().cloned().collect();
        if reversed == blk.lines {
            return false; // 回文块：no-op
        }
        self.apply_line_block(&blk, &reversed, &map);
        true
    }

    /// P124：带键行排序内核（数值/长度共用）——有键行稳定排序，无键行
    /// 恒排末尾、相对次序不变（升/降序都如此，保证「无键行找得到」）。
    /// 已有序 → 幂等 no-op。
    fn sort_lines_with_key(
        &mut self,
        order: SortOrder,
        key_of: impl Fn(&str) -> Option<i128>,
    ) -> bool {
        let blk = self.collect_line_block();
        let n = blk.lines.len();
        if n <= 1 {
            return false;
        }
        let keys: Vec<Option<i128>> = blk.lines.iter().map(|l| key_of(l)).collect();
        let mut with_key: Vec<usize> = (0..n).filter(|&i| keys[i].is_some()).collect();
        let without_key: Vec<usize> = (0..n).filter(|&i| keys[i].is_none()).collect();
        match order {
            SortOrder::Ascending => with_key.sort_by_key(|&i| keys[i].unwrap_or(0)),
            SortOrder::Descending => {
                with_key.sort_by_key(|&i| std::cmp::Reverse(keys[i].unwrap_or(0)))
            }
        }
        let perm: Vec<usize> = with_key.into_iter().chain(without_key).collect();
        let mut map = vec![None; n];
        for (new_rel, &old_rel) in perm.iter().enumerate() {
            map[old_rel] = Some(new_rel);
        }
        let sorted: Vec<String> = perm.iter().map(|&i| blk.lines[i].clone()).collect();
        if sorted == blk.lines {
            return false; // 已有序：幂等 no-op
        }
        self.apply_line_block(&blk, &sorted, &map);
        true
    }

    /// P124：按数值排序——行内第一个带符号十进制整数为键（[`extract_leading_int`]）。
    pub fn sort_lines_numeric(&mut self, order: SortOrder) -> bool {
        self.sort_lines_with_key(order, extract_leading_int)
    }

    /// P124：按行长排序——行字符数为键（CJK 计 1，与编辑器列口径同源）。
    pub fn sort_lines_length(&mut self, order: SortOrder) -> bool {
        self.sort_lines_with_key(order, |l| Some(l.chars().count() as i128))
    }

    /// P124：去连续重复行——每段连续重复只保留首次出现（触及块/全文；
    /// 全无连续重复时幂等 no-op；书签：保留行搬迁、重复行随行丢弃）。
    pub fn remove_consecutive_duplicate_lines(&mut self) -> bool {
        let blk = self.collect_line_block();
        let n = blk.lines.len();
        if n <= 1 {
            return false;
        }
        let keep: Vec<usize> = (0..n)
            .filter(|&i| i == 0 || blk.lines[i] != blk.lines[i - 1])
            .collect();
        if keep.len() == n {
            return false; // 无连续重复：no-op
        }
        let mut map = vec![None; n];
        for (new_rel, &old_rel) in keep.iter().enumerate() {
            map[old_rel] = Some(new_rel);
        }
        let kept: Vec<String> = keep.iter().map(|&i| blk.lines[i].clone()).collect();
        self.apply_line_block(&blk, &kept, &map);
        true
    }

    /// 去除重复行：保留首次出现、其余行相对次序不变。返回是否改动。
    ///
    /// - 有选区只清触及块，无选区清全文档；逐字节整行比对（含空白差异）；
    /// - 无重复 / 块内不足两行时不动、不产快照（幂等 no-op）；
    /// - 书签跟随：保留行的书签搬到新位置，重复项的书签随行丢弃。
    pub fn remove_duplicate_lines(&mut self) -> bool {
        let blk = self.collect_line_block();
        if blk.lines.len() <= 1 {
            return false;
        }
        let n = blk.lines.len();
        let mut seen: HashSet<&str> = HashSet::with_capacity(n);
        // 旧块内相对位置 → 新块内位置；None = 该行是重复项，内容消失
        let mut map: Vec<Option<usize>> = vec![None; n];
        let mut kept: Vec<String> = Vec::with_capacity(n);
        for (rel, line) in blk.lines.iter().enumerate() {
            if seen.insert(line.as_str()) {
                map[rel] = Some(kept.len());
                kept.push(line.clone());
            }
        }
        if kept.len() == n {
            return false; // 本就无重复：幂等 no-op 不产生撤销快照
        }
        self.apply_line_block(&blk, &kept, &map);
        true
    }

    /// Tab↔空格互转：有选区只转触及块，无选区转全文档。返回是否改动。
    ///
    /// - M2/I2：制表位宽度取本页生效宽度（默认自动仍是 4；I2 渲染层暂未接线）
    ///   （宽字符占 2 显示列也计入制表位推进，`中\tX` 的 Tab 落到列 4）；
    /// - 无变化时不动、不产快照（幂等 no-op）；行数不变 → 恒等映射，
    ///   书签原位保留。
    pub fn convert_tabs_spaces(&mut self, kind: TabSpaceKind) -> bool {
        let blk = self.collect_line_block();
        let tab_width = self.tab_width;
        let mut changed = false;
        let lines: Vec<String> = blk
            .lines
            .iter()
            .map(|s| {
                let t = match kind {
                    TabSpaceKind::LeadingTabsToSpaces => expand_tabs_in(s, true, tab_width),
                    TabSpaceKind::AllTabsToSpaces => expand_tabs_in(s, false, tab_width),
                    TabSpaceKind::LeadingSpacesToTabs => entab_leading_ws(s, tab_width),
                };
                // 长度可能碰巧相等（列 3 处的 1 个 Tab ↔ 1 空格），必须按值比对
                changed |= t != *s;
                t
            })
            .collect();
        if !changed {
            return false;
        }
        self.apply_line_block_same_line_count(&blk, &lines);
        true
    }

    /// 合并行：触及块合成一行；无选区 = 当前行并入下一行。返回是否改动。
    ///
    /// - 连接口径：各行 `trim()` 后以**单个空格**连接，空白行直接消失；
    ///   全空块合并为一个空行（行数缩减本身就是改动）；
    /// - 书签：首行内容前缀幸存 → 块内书签全部收敛到合并后的首行；
    ///   其余行的书签随行并入丢弃（撤销可整体找回）；
    /// - 无选区且已在末行 / 块内不足两行 → no-op 不产快照。
    pub fn merge_lines(&mut self) -> bool {
        let count = self.doc.line_count();
        let (a, b) = if self.has_selection() {
            self.touched_lines()
        } else {
            let a = self.cursor.line.min(count.saturating_sub(1));
            if a + 1 >= count {
                return false; // 末行没有「下一行」可并
            }
            (a, a + 1)
        };
        let start = self.doc.line_to_char(a);
        let end = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            self.doc.text_len()
        };
        // 区域尾是否以一个行界收尾（全集见 [`char_before_is_line_break`]，P462）：
        // 决定重建时是否补回
        // 块尾换行——选中真实末行（其行尾即文档末尾换行）时同样成立，
        // 不能只看「块不在文档末尾」
        let len = self.doc.text_len();
        let nl_tail = end == len && end > start && self.last_char_is_line_break();
        // 幻影末行排除：仅当 b 本身就是文档最后一行（ropey 在尾随换行后
        // 多出的空壳行）且区域确以换行收尾。b 是唯一真实行的场景无从回
        // 退，直接按无可并内容处理。
        let last = if nl_tail && b == count - 1 {
            if b > a {
                b - 1
            } else {
                return false;
            }
        } else {
            b
        };
        if last <= a {
            return false; // 触及块实际不足两行
        }
        let bodies: Vec<String> = (a..=last).map(|i| self.line_body_without_eol(i)).collect();
        let mut joined = String::new();
        for part in &bodies {
            let t = part.trim();
            if t.is_empty() {
                continue;
            }
            if !joined.is_empty() {
                joined.push(' ');
            }
            joined.push_str(t);
        }
        let blk = LineBlock {
            a,
            b,
            start,
            end,
            push_nl: end < len || nl_tail,
            lines: bodies,
        };
        let n = last - a + 1;
        let map: Vec<Option<usize>> = (0..n)
            .map(|rel| if rel == 0 { Some(0) } else { None })
            .collect();
        self.apply_line_block(&blk, &[joined], &map);
        // 块由 n 行并为 1 行：块尾之下的书签整体上移 n-1 行
        self.shift_bookmarks_below(blk.b, -(n as isize - 1));
        true
    }

    /// 拆分行。返回是否改动。
    ///
    /// - 无选区：在光标处断行（回车等价的可重映射动作）；
    /// - 有选区：把选中文本独立成行——选区前后各插一个换行，前后残文
    ///   各留原行（「摘出片段」语义）；
    /// - 单次快照、主导行尾重建（选区内混合行尾归一）、书签按行结构
    ///   下推/保留：首行（残文前缀所在行）书签原位，其余被拆行的书签
    ///   并入块尾残文行；
    /// - 断在既有行界上（选区就是一个换行／空行正中断行）＝**与回车同款，多出一个
    ///   空行**，不是 no-op：这条语义由 `split_line_cursor_selection_and_noop` 与
    ///   `split_line_treats_exotic_breaks_like_the_dominant_one` 的参照格钉着，
    ///   要改成语义级"行界当分隔符"得先重开那条裁决（旧注释写的"前后皆空 ⇒ 内容不变
    ///   不产快照"与机制不符，第 352 轮按读数改掉）。
    pub fn split_line(&mut self) -> bool {
        // P461：问「有选区吗」走唯一那把尺，不问 `anchor`——同位的锚点屏幕上看不见。
        let (s, e) = if self.has_selection() {
            self.ordered_selection().expect("有可见选区必有有序区间")
        } else {
            (self.cursor, self.cursor)
        };
        let ls = s.line;
        let le = e.line;
        // 三段重建：pre | 选中文本（内部换行归一为主流行尾再切开）| post
        // （行尾符号本身由 apply_line_block 按主导行尾统一补回，此处不碰）
        let off_s = self.doc.line_to_char(ls) + s.col.min(self.line_display_len(ls));
        let off_e = self.doc.line_to_char(le) + e.col.min(self.line_display_len(le));
        let pre = {
            let body = self.line_body_without_eol(ls);
            let cut = s.col.min(body.chars().count());
            body.chars().take(cut).collect::<String>()
        };
        let post = {
            let body = self.line_body_without_eol(le);
            let cut = e.col.min(body.chars().count());
            body.chars().skip(cut).collect::<String>()
        };
        let middle_raw = if off_e > off_s {
            self.doc.slice_text(off_s, off_e)
        } else {
            String::new()
        };
        // 选区文本内的行尾统一到主流行尾（P26 口径的逆用：\r\n/\r → \n）
        let middle_normalized = {
            let eol = self.doc.line_ending();
            eol.normalize(&middle_raw)
        };
        let middle: Vec<String> = if middle_normalized.is_empty() {
            Vec::new()
        } else {
            // 切分按行界全集（R-22）：旧写法 `trim_end_matches('\n').split('\n')`
            // 只认 LF ⇒ ①CRLF 文档上 `\r` 被留在片段尾部，join 回主导行尾后凭空
            // 多出一个空行；②VT/FF/NEL/LS/PS 根本不切开，书签映射按少的行数记账。
            let trimmed = editpad_core::trim_end_line_breaks(&middle_normalized);
            let mut parts = Vec::new();
            editpad_core::for_each_line(trimmed, |_, body| parts.push(body.to_owned()));
            parts
        };
        // 区域尾形态：与 merge 同一通判——选中真实末行时其行尾即文档
        // 末尾换行，重建必须补回；无尾随换行的文档则不加
        let count = self.doc.line_count();
        let start_off = self.doc.line_to_char(ls);
        let end_off = if le + 1 < count {
            self.doc.line_to_char(le + 1)
        } else {
            self.doc.text_len()
        };
        let len = self.doc.text_len();
        let nl_tail = end_off == len && end_off > start_off && self.last_char_is_line_break();
        let mut new_lines = Vec::with_capacity(middle.len() + 2);
        new_lines.push(pre);
        new_lines.extend(middle.iter().cloned());
        new_lines.push(post);
        // no-op 守卫：新旧逐行一致才真的什么都不动。⚠️ 空行正中断行**不**命中这一条
        // （那边产出 ["", ""] 而旧行是 [""]）＝有意多出一个空行，与回车同款。
        let old_lines: Vec<String> = (ls..=le).map(|i| self.line_body_without_eol(i)).collect();
        if new_lines == old_lines {
            return false;
        }
        // 书签映射：rel0 = pre 行原位；rel k>0 的行内容主体搬到新位置 k
        // （k ≤ middle.len() 时），越界（单行摘出场景）并入块尾 post 行
        let n_new = new_lines.len();
        let span = le - ls;
        let mut map: Vec<Option<usize>> = Vec::with_capacity(span + 1);
        for rel in 0..=span {
            map.push(if rel == 0 {
                Some(0)
            } else if rel <= middle.len() {
                Some(rel)
            } else {
                Some(n_new - 1)
            });
        }
        let blk = LineBlock {
            a: ls,
            b: le,
            start: start_off,
            end: end_off,
            push_nl: end_off < len || nl_tail,
            lines: old_lines,
        };
        self.apply_line_block(&blk, &new_lines, &map);
        // 块行数增量 = 新行数 - 原行数：块尾之下的书签整体平移
        self.shift_bookmarks_below(le, new_lines.len() as isize - blk.lines.len() as isize);
        // 光标落到断出的新内容行首（无选区 = 后半段行首；选区 = 摘出行首）
        let target = (ls + 1).min(self.doc.line_count().saturating_sub(1));
        self.cursor = CursorPos {
            line: target,
            col: 0,
        };
        self.ensure_visible();
        true
    }

    /// 删除空行/空白行：有选区只清触及块，无选区清全文档。返回是否改动。
    ///
    /// - 幻影末行不参与（尾随换行的有无形态保持，P77 教训口径）；
    /// - 书签随幸存行搬到压缩后的新位置，被删行的书签丢弃（可撤销找回）；
    /// - 无可删行 → no-op 不产快照。
    pub fn delete_empty_lines(&mut self, kind: BlankKind) -> bool {
        let mut blk = self.collect_line_block();
        let mut kept: Vec<String> = Vec::with_capacity(blk.lines.len());
        let mut map: Vec<Option<usize>> = Vec::with_capacity(blk.lines.len());
        for line in &blk.lines {
            let blank = match kind {
                BlankKind::Empty => line.is_empty(),
                BlankKind::Whitespace => line.trim().is_empty(),
            };
            if blank {
                map.push(None);
            } else {
                map.push(Some(kept.len()));
                kept.push(line.clone());
            }
        }
        if kept.len() == blk.lines.len() {
            return false; // 无可删行：幂等 no-op 不产生撤销快照
        }
        // P463：空文档的形状＝`collect_line_block` 给出一行、那一行是空的 ⇒ `kept` 少一行，
        // 于是上面那条"无可删行"抓不到它；而块本身覆盖零个字符（`start == end`），
        // 重建出来还是零个字符 ⇒ **文档一字未动却照样 snapshot、返回 true**，
        // 应用层据此置脏、排自动保存、撤销栈多一个空组（第一下 Ctrl+Z 像没反应）。
        // 判据取"这个动作有没有后果"而不是"行数有没有变"——同族的 P351 口径。
        if kept.is_empty() && blk.start == blk.end {
            return false;
        }
        let delta = kept.len() as isize - blk.lines.len() as isize;
        // 全删空的特殊形态学：块内一行不剩时，重建串为空，push_nl 的
        // 直觉（「补回块尾换行」）不再适用——此时它决定的是**前后内容的
        // 衔接符**：
        // * 块在文档头或顶到文档尾：外侧本无另一段内容（或其行尾已在
        //   块外），多插一个换行就是凭空多出的空行 → 不补；
        // * 块夹在两段内容中间：左右行各自的换行一个在块前、一个被并进
        //   了删除区，必须补一个换行否则相邻内容粘连成一行。
        if kept.is_empty() {
            blk.push_nl = blk.start > 0 && blk.end < self.doc.text_len();
        }
        self.apply_line_block(&blk, &kept, &map);
        // 净删了若干行：块尾之下的书签整体上移
        self.shift_bookmarks_below(blk.b, delta);
        // 恰在块边界（本操作的旧幻影末行）上的书签不会被上面那句搬走，而
        // 新行数域已经容不下它——留着会让 F2 跳到越界行、下一次打字在
        // `line_to_char` 处 panic。收缩之后按新行数域收一遍（快照已在前一步
        // 入栈，撤销照常找回）。
        let line_count = self.doc.line_count();
        self.bookmarks.retain(|&l| l < line_count);
        true
    }

    /// 是否有非空列块选区。
    pub fn has_block(&self) -> bool {
        self.block_sel.is_some_and(|b| !b.is_empty())
    }

    /// 清除列块选区。返回是否原本存在块（调用方据此决定是否刷新）。
    pub fn clear_block(&mut self) -> bool {
        self.block_dragging = false;
        self.block_sel.take().is_some()
    }

    /// Alt+Shift 按下：以命中点为锚角开始块选拖拽。
    /// 第 73 轮 ⑯：软换行开态直接拒绝（设计 §4.10 互斥——列块依赖整行
    /// 矩形列几何，折行形态下无意义；开启软换行本身也会清掉既有块）。
    pub(crate) fn begin_block_select(&mut self, at: CursorPos) {
        if self.wrap.borrow().enabled {
            return;
        }
        // B10：多光标态与列块互斥（设计 §4 #5）——先折叠再建块。
        // Alt+Click 加光标分支先于本函数裁决，此处为双保险。
        self.collapse_multi();
        self.block_dragging = true;
        self.block_sel = Some(BlockSel {
            anchor: at,
            head: at,
        });
        // 块态与单选区互斥
        self.anchor = None;
        self.break_typing();
    }

    /// 拖拽中：更新对角（渲染实时跟随；无效中间态允许存在）。
    pub(crate) fn update_block_select(&mut self, to: CursorPos) {
        if let Some(b) = &mut self.block_sel {
            b.head = to;
        }
    }

    /// 松开鼠标：结束拖拽。返回是否留下有效块（空块自动清除——单击
    /// Alt+Shift 不应残留任何状态）。
    pub(crate) fn finish_block_select(&mut self) -> bool {
        self.block_dragging = false;
        match self.block_sel {
            Some(b) if !b.is_empty() => true,
            _ => {
                self.block_sel = None;
                false
            }
        }
    }

    /// 归一化块矩形 (r0, r1, c0, c1)；每行的实际右界会被该行长度截断
    /// （短行自动到行尾——主流编辑器同口径），由消费方各自处理。
    pub(crate) fn active_block(&self) -> Option<(usize, usize, usize, usize)> {
        let b = self.block_sel?;
        let (r0, r1, c0, c1) = b.normalized();
        (!b.is_empty()).then_some((r0, r1, c0, c1))
    }

    /// 复制块内容：各行截取片段以 `\n` 连接（不含行尾符；短行取到行尾）。
    /// 无块 → None。
    pub fn block_copy_text(&self) -> Option<String> {
        let (r0, r1, c0, c1) = self.active_block()?;
        let mut parts: Vec<String> = Vec::with_capacity(r1 - r0 + 1);
        for line in r0..=r1 {
            let start = self.doc.line_to_char(line);
            let len = self.line_display_len(line);
            let a = start + c0.min(len);
            let b = start + c1.min(len);
            if b > a {
                parts.push(self.doc.slice_text(a, b));
            } else {
                parts.push(String::new());
            }
        }
        Some(parts.join("\n"))
    }

    /// 删除块内容：逐行移除 [c0, c1) 片段（短行无内容则跳过该行），
    /// 行数不变 → 书签原位。产快照；成功后清块、光标落块左上角。
    /// 返回是否改动。
    pub fn delete_block_content(&mut self) -> bool {
        let Some((r0, r1, c0, c1)) = self.active_block() else {
            return false;
        };
        // 预检是否有任一行确有可删内容，全空则 no-op 不产快照
        let spans: Vec<(usize, usize, usize)> = (r0..=r1)
            .filter_map(|line| {
                let start = self.doc.line_to_char(line);
                let len = self.line_display_len(line);
                let a = start + c0.min(len);
                let b = start + c1.min(len);
                (b > a).then_some((a, b, len))
            })
            .collect();
        if spans.is_empty() {
            return false;
        }
        self.snapshot();
        // 从后往前删，前面的偏移不受影响
        for (a, b, _) in spans.iter().rev() {
            self.doc.remove_range(*a, *b);
        }
        self.invalidate_highlight_from(self.doc.line_to_char(r0));
        self.max_cols_stale = true;
        self.block_sel = None;
        self.cursor = CursorPos {
            line: r0,
            col: c0.min(self.line_display_len(r0)),
        };
        self.ensure_visible();
        true
    }

    /// 向块内插入文本（v2）：
    /// * 单行文本 → 逐行填入同一内容（v1 口径）；
    /// * 多行文本 → **循环填充**，块内第 i 行取文本第 `i % 文本行数` 行
    ///   （行数一致时逐行对应，不足时循环续用，主流列块粘贴手感）；
    /// * 文本行数多于块行数 → **块扩展**，余下行作为新行插到块末行
    ///   下方（下方内容与书签整体下移；新行以主导行尾收尾）。
    ///
    /// 行尾一律归一到主导行尾再切行；尾部孤立换行视为分隔符而非填充行。
    /// 产快照；成功后清块、光标落首行插入文本之后。返回是否改动。
    pub fn insert_into_block(&mut self, text: &str) -> bool {
        let Some((r0, r1, c0, c1)) = self.active_block() else {
            return false;
        };
        let eol = self.doc.line_ending();
        let normalized = eol.normalize(text);
        let mut lines: Vec<&str> = normalized.split(eol.newline()).collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        if lines.is_empty() || lines.iter().all(|l| l.is_empty()) {
            return false;
        }
        let rows = r1 - r0 + 1;
        // 填进去的内容与块里原有的一字不差 ⇒ 整次操作没有任何后果：不产撤销
        // 快照、不吃块、不挪光标。口径同 `convert_case` 的 `out == src` 与
        // `sort_lines` 的「已有序」（P351／P463＝没有后果的动作不留状态后果）。
        // 块扩展那一支必然改变正文，故只在 `lines.len() <= rows` 时才可能命中；
        // 这里逐行比对的区间算式与下面的写入循环逐字同一份，不留第二把尺。
        if lines.len() <= rows
            && (0..rows).all(|offset| {
                let line = r0 + offset;
                let start = self.doc.line_to_char(line);
                let len = self.line_display_len(line);
                let a = start + c0.min(len);
                let b = start + c1.min(len);
                self.doc.slice_text(a, b) == lines[offset % lines.len()]
            })
        {
            return false;
        }
        self.snapshot();
        // 逐行删旧块内容 [c0, c1) 再填入（从后往前，前面的偏移不受影响）
        for offset in (0..rows).rev() {
            let line = r0 + offset;
            let fill = lines[offset % lines.len()];
            let start = self.doc.line_to_char(line);
            let len = self.line_display_len(line);
            let a = start + c0.min(len);
            let b = start + c1.min(len);
            if b > a {
                self.doc.remove_range(a, b);
            }
            self.doc.insert(a, fill);
        }
        // 块扩展：文本行数多于块行数 → 余下行插到块末行下方。
        // 块末行本身无行尾时先补一个换行单元把它与新增行隔开
        if lines.len() > rows {
            let extra = &lines[rows..];
            let eol_str = eol.newline();
            let bare_last = {
                // 行尾判据引用 core 那一份（`trim_line_breaks` 认全异体行界，定案 R-11
                // 「读按全集」）：只比 `'\n'`/`'\r'` 会把以 VT/FF/NEL/LS/PS 收尾的行
                // 当成「没有行尾」，于是这里先补一个换行单元 ⇒ 凭空多出一整行空行。
                // 剥掉了东西＝那一行本来就带行尾。
                let last = self.doc.line_str(r1);
                editpad_core::trim_line_breaks(&last).len() == last.len()
            };
            let mut insert = String::new();
            if bare_last {
                insert.push_str(eol_str);
            }
            insert.push_str(&extra.join(eol_str));
            insert.push_str(eol_str);
            let at = self.doc.line_to_char((r1 + 1).min(self.doc.line_count()));
            self.doc.insert(at, &insert);
            self.shift_bookmarks_below(r1, extra.len() as isize);
        }
        self.invalidate_highlight_from(self.doc.line_to_char(r0));
        self.max_cols_stale = true;
        self.block_sel = None;
        let new_col = c0 + lines[0].chars().count();
        self.cursor = CursorPos {
            line: r0,
            col: new_col.min(self.line_display_len(r0)),
        };
        self.ensure_visible();
        true
    }

    /// 行注释前缀（第 64 轮，2026-10-16 档1 把判据下沉到 core）：按当前语法名
    /// 取行注释前缀，未知语法默认 `//`。块注释不入表（`/* */` 需要成对处理，
    /// 超出本动作的「整行」范畴）。
    ///
    /// 表为什么搬走：原先这张表住在 app 里、键是**小写的 VS Code 名**
    /// （`shellscript`/`bash`/`toml`/`ini`/`properties`），而 syntect 内置包 75 个语法的
    /// 实名是「Bourne Again Shell (bash)」「Editpad TOML」「Java Properties」……
    /// 一个都对不上 ⇒ bash/Makefile/TOML/Haskell/Lisp/Clojure/MATLAB/LaTeX/ASP
    /// 全落进 `_ => "//"`，Ctrl+Q 往 `#` 系与 `--` 系语言里插 `//`。
    /// 判据现在是 [`editpad_core::line_comment_prefix`]，键与取值都由用例逐格钉住。
    pub(crate) fn comment_prefix_for(&self) -> Option<&'static str> {
        editpad_core::line_comment_prefix(self.highlight_syntax_name().as_deref())
    }

    /// 行注释切换（Ctrl+Q）。有选区只作用触及块，无选区全文。
    /// 返回是否改动。
    ///
    /// - 判定：块内**全部非空行的缩进后都已带本前缀** → 去（每行剥一层：
    ///   前缀 + 紧随的一个空格，若有）；否则 → 加（在每行首个非空白字符
    ///   前插 `前缀 + 空格`；纯空行跳过不参与）；
    /// - 行数不变 → 恒等映射书签原位；无变化 no-op 不产快照；
    /// - 前缀只认「缩进后紧跟」——字符串里出现的 `//` 不受影响（不做
    ///   语法感知是既有取舍，与括号匹配同口径）；
    /// - 语法没有行注释前缀（`comment_prefix_for` 给 `None`，即 Markdown）⇒
    ///   一个字都不动、返回 false，消息层给一句状态栏。
    pub fn toggle_line_comment(&mut self) -> bool {
        let Some(prefix) = self.comment_prefix_for() else {
            return false;
        };
        let blk = self.collect_line_block();
        let is_commented = |s: &str| -> bool {
            let t = s.trim_start();
            !t.is_empty() && t.starts_with(prefix)
        };
        let commentable: Vec<bool> = blk.lines.iter().map(|s| !s.trim().is_empty()).collect();
        // 全部非空行已注释 → 去一层；否则加一层
        let unwrap_mode = blk
            .lines
            .iter()
            .zip(commentable.iter())
            .all(|(s, &c)| !c || is_commented(s));
        let mut changed = false;
        let lines: Vec<String> = blk
            .lines
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if !commentable[i] {
                    return s.clone();
                }
                let out = if unwrap_mode {
                    // 剥：缩进保留，去前缀 + 至多一个紧随空格
                    let t = s.trim_start();
                    let ind = &s[..s.len() - t.len()];
                    let rest = &t[prefix.len()..];
                    let rest = rest.strip_prefix(' ').unwrap_or(rest);
                    format!("{ind}{rest}")
                } else {
                    // 加：插到首个非空白字符前
                    let t = s.trim_start();
                    let ind = &s[..s.len() - t.len()];
                    format!("{ind}{prefix} {t}")
                };
                changed |= out != *s;
                out
            })
            .collect();
        if !changed {
            return false;
        }
        self.apply_line_block_same_line_count(&blk, &lines);
        true
    }

    /// 行块首行切成「缩进 / 缩进后正文」两段。`trim_start` 只会吃掉一个完整前缀，
    /// 所以字节切片落在字符边界上（与行注释那一族同一取法）。
    fn split_leading_ws(s: &str) -> (&str, &str) {
        let t = s.trim_start();
        (&s[..s.len() - t.len()], t)
    }

    /// 块注释成对标记（档5 第六笔）。判据与四档优先级、三格否决的理由都记在
    /// [`editpad_core::block_comment_delims`]。
    pub(crate) fn block_delims_for(&self) -> Option<(&'static str, &'static str)> {
        editpad_core::block_comment_delims(self.highlight_syntax_name().as_deref())
    }

    /// 块注释切换。作用域与行注释**同一口径**（共用 [`Self::collect_line_block`] 骨架）：
    /// 有可见选区＝选区触及的那几行，**没有选区＝整篇文档**——最后这条不是本轮新定的，
    /// 是行注释多年来的既有范围（`has_selection()` 为假时它返回 `(0, count-1)`；
    /// P461 之前问的是「锚点挂着吗」，于是一个屏幕上看不见的高亮会偷偷缩小作用范围）。
    /// 开标记插在首行缩进之后，闭标记接在末行正文之尾。
    ///
    /// ⚠️ 一条**同族的既有语义**，写在这儿免得下轮误判成本笔的缺陷：
    /// [`Self::apply_line_block`] 收尾把 `anchor` 清成 `None` ⇒ "连按两次"的第二下
    /// 作用范围是整篇，不是刚才那一段。行注释一直是这个形状（它的往返用例从不设选区，
    /// 所以从没照到过）。要不要让注释类动作保留刚才那段选区，是一条要用户点单的
    /// 既有行为变更，不在本笔顺手改。
    ///
    /// - 判定：首行缩进后正好是开标记 **且** 末行（去行尾空白后）正好以闭标记结尾
    ///   ⇒ 剥掉这一对；否则加上一对 ⇒ **再按一次回到原样**（往返恒等由用例钉）；
    /// - 标记**原样插、原样剥，绝不自己补空格**：现量里 HTML 给的是 `"<!-- "`／`" -->"`
    ///   （自带那截空格），而 C 家族给 `"/*"`／`"*/"`（不带）。补了就是两种语言两种错；
    /// - 整块一个非空白字符都没有 ⇒ 拒绝。给空文档插出一对 `/**/` 不是"注释了空行"，
    ///   是把噪声变成哑剧；与行注释"纯空行跳过不参与"同一克制；
    /// - 解包会把末行的行尾空白一并收掉（那是标记自己那截排版，不值得为它多留一条
    ///   保空白的分支）⇒ 往返恒等的成立条件是"原文没有行尾空白"；
    /// - 行数不变 ⇒ 书签恒等映射；无变化 no-op 不产快照；一次写回＝**一个撤销组**；
    /// - 这门语法没有可用的块注释（Python／YAML／bash／Makefile／JSON／Ruby／MATLAB…，
    ///   判据给 `None`）⇒ 一个字都不动、返回 false，消息层给一句状态栏。
    pub fn toggle_block_comment(&mut self) -> bool {
        let Some((open, close)) = self.block_delims_for() else {
            return false;
        };
        let blk = self.collect_line_block();
        if blk.lines.is_empty() || blk.lines.iter().all(|l| l.trim().is_empty()) {
            return false;
        }
        let last = blk.lines.len() - 1;
        let (ind, first_body) = Self::split_leading_ws(&blk.lines[0]);
        let wrapped = first_body.starts_with(open)
            && blk.lines[last].trim_end().ends_with(close)
            // 同一行时两条标记不能互相越过（`/* */` 之外不该被认成"已注释"）
            && (last > 0 || first_body.len() >= open.len() + close.len());
        let mut lines: Vec<String> = blk.lines.clone();
        match (wrapped, last) {
            (true, 0) => {
                let inner = first_body[open.len()..].trim_end();
                let inner = inner.strip_suffix(close).unwrap_or(inner);
                lines[0] = format!("{ind}{inner}");
            }
            (true, _) => {
                lines[0] = format!("{ind}{}", &first_body[open.len()..]);
                let lb = blk.lines[last].trim_end();
                lines[last] = lb[..lb.len() - close.len()].to_owned();
            }
            (false, 0) => {
                let body_trim = first_body.trim_end();
                lines[0] = if body_trim.is_empty() {
                    format!("{ind}{open}{close}")
                } else {
                    format!("{ind}{open}{body_trim}{close}")
                };
            }
            (false, _) => {
                lines[0] = format!("{ind}{open}{first_body}");
                let lb = blk.lines[last].trim_end();
                lines[last] = format!("{lb}{close}");
            }
        }
        if lines == blk.lines {
            return false; // 幂等 no-op：不产快照
        }
        self.apply_line_block_same_line_count(&blk, &lines);
        true
    }

    /// 当前行是否带书签（渲染层逐可见行查询，O(log n)）。
    pub fn is_bookmarked(&self, line: usize) -> bool {
        self.bookmarks.contains(&line)
    }

    /// 全部书签行（升序）。测试与应用层诊断消费。
    pub fn bookmarked_lines(&self) -> Vec<usize> {
        self.bookmarks.iter().copied().collect()
    }

    /// 当前行书签开关。返回切换后的状态（true = 现在带书签）。
    ///
    /// 每次实际翻转都先入撤销栈（快照携带翻转前的书签集，见
    /// [`Snapshot::bookmarks`]）——书签是可回滚状态，代价是开关会打断
    /// 打字组并清空重做栈，与一切状态变更操作同待遇。
    pub fn toggle_bookmark(&mut self) -> bool {
        self.snapshot();
        let line = self.cursor.line;
        if !self.bookmarks.remove(&line) {
            self.bookmarks.insert(line);
            return true;
        }
        false
    }

    /// 清除全部书签。返回是否有清除动作（空集合为幂等 no-op，不入栈）。
    pub fn clear_bookmarks(&mut self) -> bool {
        if self.bookmarks.is_empty() {
            return false;
        }
        self.snapshot();
        self.bookmarks.clear();
        true
    }

    /// 摘掉**指定行**的书签（P318：书签列表面板的逐条「×」）。
    ///
    /// 返回是否真的摘掉一条：该行本就没书签 ⇒ 不入撤销栈、不给"已移除"的
    /// 假反馈（面板列表可能与当前状态差一帧，例如别处刚清除过）。
    pub fn remove_bookmark_at(&mut self, line: usize) -> bool {
        if !self.bookmarks.contains(&line) {
            return false;
        }
        self.snapshot();
        self.bookmarks.remove(&line);
        true
    }

    /// 升序且**剔除悬空行号**的书签行（P318：面板数据源）。
    ///
    /// 与 `scrollbar_bookmark_marks` 同一防御口径：正常路径书签随编辑再映射
    /// 不会越界，但文档变短与再映射之间没有全局锁，列出来点不动的条目比少
    /// 一条更糟。
    pub fn bookmarked_lines_in_doc(&self) -> Vec<usize> {
        let last = self.doc.line_count();
        self.bookmarks
            .iter()
            .copied()
            .filter(|&l| l < last)
            .collect()
    }

    /// 当前是否有查找命中（菜单项是否放行判据；命中表随扫描/切页作废）。
    pub fn has_find_hits(&self) -> bool {
        !self.find_hl.is_empty()
    }

    /// 当前查找命中所在的行（去重升序，且**过滤掉不在本文档行域内的行号**）。
    ///
    /// 过滤不是防御性冗余：命中表是后台扫描的产物，正文可能已被动过，
    /// 悬空行号一旦被写进书签集，跳转与渲染就得替它兜底（[`Self::hit_lines`]
    /// 是这两条路径共同的唯一数据源，收在这里判一次）。
    pub(crate) fn hit_lines(&self) -> Vec<usize> {
        let count = self.doc.line_count();
        let mut lines: Vec<usize> = self
            .find_hl
            .hits()
            .iter()
            .map(|h| h.line)
            .filter(|&l| l < count)
            .collect();
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    /// P310（路线图 A6）：把当前查找命中的所在行全部标成书签。
    /// 返回新增条数；0（无命中 / 全部已带书签）= 幂等 no-op，不入撤销栈。
    pub fn mark_hit_lines_as_bookmarks(&mut self) -> usize {
        let fresh: Vec<usize> = self
            .hit_lines()
            .into_iter()
            .filter(|l| !self.bookmarks.contains(l))
            .collect();
        if fresh.is_empty() {
            return 0;
        }
        self.snapshot();
        let n = fresh.len();
        self.bookmarks.extend(fresh);
        n
    }

    /// P310：全部命中行的文本（升序去重、按文档主导行尾连接）；无命中 ⇒ None。
    /// 与 [`Self::copy_bookmarked_lines`] 同款：只读，不改文档不置脏。
    pub fn copy_hit_lines_text(&self) -> Option<String> {
        let lines = self.hit_lines();
        if lines.is_empty() {
            return None;
        }
        let nl = self.doc.line_ending().newline();
        let mut out = String::new();
        for l in lines {
            out.push_str(&self.line_body_without_eol(l));
            out.push_str(nl);
        }
        (!out.is_empty()).then_some(out)
    }

    /// 下一个/上一个书签的行号（[`Self::next_bookmark`] 的纯查询半边）：
    /// 光标之后（前）最近者；没有更近的就回绕到第一个（最后一个）。
    pub(crate) fn next_bookmark_line(&self, forward: bool) -> Option<usize> {
        let cur = self.cursor.line;
        // 悬空行号（文档变短后尚未再映射）不参与跳转：`line_to_char` 会 panic。
        // 用迭代替 `next()/next_back()` 再过滤，回绕那一半才有可能被选中。
        let last = self.doc.line_count();
        if forward {
            self.bookmarks
                .range((std::ops::Bound::Excluded(cur), std::ops::Bound::Unbounded))
                .chain(self.bookmarks.range(..=cur))
                .find(|&&l| l < last)
                .copied()
        } else {
            self.bookmarks
                .range((std::ops::Bound::Unbounded, std::ops::Bound::Excluded(cur)))
                .rev()
                .chain(self.bookmarks.range(cur..).rev())
                .find(|&&l| l < last)
                .copied()
        }
    }

    /// 跳到下一个（`forward`）/上一个书签。唯一书签恰为当前行时原地不动
    /// 并返回 false；无任何书签同理。纯光标移动：不产生快照，但按 P37
    /// 口径打断打字组。
    pub fn next_bookmark(&mut self, forward: bool) -> bool {
        let Some(target) = self.next_bookmark_line(forward) else {
            return false;
        };
        if target == self.cursor.line {
            return false;
        }
        self.break_typing();
        self.note_nav_origin(); // P312：书签跳转 = 远距离跳转，记出发点
        self.anchor = None;
        self.cursor = CursorPos {
            line: target,
            col: 0,
        };
        self.ensure_visible();
        true
    }

    /// 复制全部标记行：按升序取各行正文（剥换行单元）以主导行尾连接，
    /// 每行末尾都带行尾——粘贴到他处保持整行语义。无书签返回 None。
    /// 只读操作：不改文档、不置脏、不产快照。
    pub fn copy_bookmarked_lines(&self) -> Option<String> {
        if self.bookmarks.is_empty() {
            return None;
        }
        let nl = self.doc.line_ending().newline();
        let mut out = String::new();
        for &l in &self.bookmarks {
            if l >= self.doc.line_count() {
                continue; // 防御：悬空行号不参与（正常路径不可达）
            }
            out.push_str(&self.line_body_without_eol(l));
            out.push_str(nl);
        }
        (!out.is_empty()).then_some(out)
    }

    /// 删除全部标记行（含各自行尾）。返回是否发生删除。
    ///
    /// * 字节区间按原文档一次算齐、自底向上逐段移除——高地址段先行，
    ///   低地址偏移全程有效；
    /// * 连续标记行合并成一段，最小化 remove 次数；
    /// * 幻影末行（文档以换行收尾时空出的末行）单独被标记时退化为吃掉
    ///   它前面的换行单元，与 [`Self::delete_current_lines`] 的幻影分支
    ///   同口径；
    /// * 成功后书签集合自然清空（删的就是全部书签行）；撤销经快照把
    ///   文本与书签一并找回。
    pub fn remove_bookmarked_lines(&mut self) -> bool {
        if self.bookmarks.is_empty() {
            return false;
        }
        let count = self.doc.line_count();
        let len = self.doc.text_len();
        let marked = self.bookmarked_lines();

        // 连续行合并成段 [r0..=r1]
        let mut runs: Vec<(usize, usize)> = Vec::with_capacity(marked.len());
        let mut r0 = marked[0];
        let mut prev = marked[0];
        for &l in &marked[1..] {
            if l == prev + 1 {
                prev = l;
            } else {
                runs.push((r0, prev));
                r0 = l;
                prev = l;
            }
        }
        runs.push((r0, prev));

        // 段 → 字节区间
        let mut spans: Vec<(usize, usize)> = Vec::with_capacity(runs.len());
        let mut first_deleted_at = usize::MAX;
        for (a, b) in runs {
            let start = self.doc.line_to_char(a);
            let end = if b + 1 < count {
                self.doc.line_to_char(b + 1)
            } else {
                len
            };
            if start < end {
                spans.push((start, end));
            } else if start > 0 {
                // 幻影末行空壳单标：改为移除其前面的换行单元（\r\n 整体）。
                // 同 delete_current_lines：start == 1 时必非 CRLF，先判 ≥ 2
                // 再回看，防文档恰为一个换行符时下溢。
                let crlf = start >= 2 && self.doc.slice_text(start - 2, start) == "\r\n";
                spans.push((start - usize::from(crlf) - 1, start));
            }
            // start == end == 0：空文档唯一空行被标，无可删（跳过）
            first_deleted_at = first_deleted_at.min(spans.last().map_or(usize::MAX, |r| r.0));
        }
        if spans.is_empty() {
            return false;
        }

        self.snapshot();
        spans.sort_unstable_by_key(|x| std::cmp::Reverse(x.0)); // 自底向上
        for (s, e) in spans {
            self.doc.remove_range(s, e);
        }
        let at = first_deleted_at.min(self.doc.text_len());
        let line = self.doc.char_to_line(at);
        let col = at - self.doc.line_to_char(line);
        self.cursor = CursorPos { line, col };
        self.anchor = None;
        self.invalidate_highlight_from(at);
        // 行结构整体变化——列高水位交惰性收敛（P45 口径）
        self.max_cols_stale = true;
        self.bookmarks.clear();
        self.ensure_visible();
        true
    }

    /// 变化点之后的书签整体平移 `delta`（行号 > `from_exclusive` 参与；
    /// 平移出文档范围（≤0）的书签丢弃——防御，正常路径不可达）。
    pub(crate) fn remap_shift_below(&mut self, from_exclusive: usize, delta: isize) {
        if delta == 0 || self.bookmarks.is_empty() {
            return;
        }
        self.bookmarks = self
            .bookmarks
            .iter()
            .filter_map(|&l| {
                let moved = if l > from_exclusive {
                    l as isize + delta
                } else {
                    l as isize
                };
                usize::try_from(moved).ok()
            })
            .collect();
    }

    /// 删除 `[first, first+count)` 行后的重映射：区间内书签随行消失，
    /// 其后整体上移 count（[`Self::delete_current_lines`] /
    /// [`Self::remove_bookmarked_lines`] 幻影分支共用）。
    pub(crate) fn remap_removed_rows(&mut self, first: usize, count: usize) {
        let gone_end = first + count;
        self.bookmarks = self
            .bookmarks
            .iter()
            .filter_map(|&l| match l {
                _ if l >= gone_end => Some(l - count),
                _ if l >= first => None,
                _ => Some(l),
            })
            .collect();
    }

    /// 两行并成一行的重映射（回退删除换行单元 / Delete 吞掉换行单元）：
    /// 被吞行与幸存行的书签取**并集**落在幸存行上（任一来源有标记即视
    /// 为合并结果有标记），其后行号整体 −1。
    pub(crate) fn remap_merge_pair(&mut self, survivor: usize, gone: usize) {
        let had_gone = self.bookmarks.remove(&gone);
        if had_gone {
            self.bookmarks.insert(survivor);
        }
        self.remap_shift_below(gone, -1);
    }

    /// 跨行区域被替换（选区删除/替换、跨行选区粘贴）的重映射：
    /// * 起点行前缀幸存（`start_keeps` = 选区起点列 > 0）时保留自身书签，
    ///   整行被吃掉则丢弃；
    /// * 终点行内容必有幸存部分（终点列 > 0 剩后缀；= 0 则整行并入结果
    ///   行）→ 其书签恒**并入**结果行；
    /// * 中间整行内容消失 → 书签丢弃；
    /// * 其后行按消失行数 `vanished` 上移。
    pub(crate) fn remap_replaced_span(
        &mut self,
        start_line: usize,
        start_keeps: bool,
        end_line: usize,
        vanished: usize,
    ) {
        // 结果行书签 = (起点行自身 ∧ 前缀幸存) ∨ 终点行并入——两项独立
        // 成立即保留，起点行整行被吃不得连坐终点行并进来的书签
        let had_start = self.bookmarks.contains(&start_line) && start_keeps;
        let had_end = self.bookmarks.remove(&end_line);
        if had_start || had_end {
            self.bookmarks.insert(start_line);
        } else {
            self.bookmarks.remove(&start_line);
        }
        let interior: Vec<usize> = self
            .bookmarks
            .range(start_line + 1..end_line)
            .copied()
            .collect();
        for l in interior {
            self.bookmarks.remove(&l);
        }
        self.remap_shift_below(end_line, -(vanished as isize));
    }

    /// 块级重排（排序/去重）的按映射搬迁：`map[rel]` = 块内原第 rel 行的
    /// 新位置；`None` = 该行内容消失（去重的重复项），书签丢弃。映射表
    /// 不覆盖的行（如块外的幻影末行）原位保留——排序/去重不改变块前行数
    /// 与尾随换行的有无，幻影行号恒不变。
    pub(crate) fn remap_block_mapping(&mut self, start_line: usize, map: &[Option<usize>]) {
        if self.bookmarks.is_empty() {
            return;
        }
        let mut out = BTreeSet::new();
        for &l in &self.bookmarks {
            let new_line = match l.checked_sub(start_line).and_then(|rel| map.get(rel)) {
                Some(Some(new_rel)) => start_line + new_rel,
                Some(None) => continue,
                None => l,
            };
            out.insert(new_line);
        }
        self.bookmarks = out;
    }

    /// 第 62 轮：块外书签平移。合并/拆分/删空行经 [`Self::apply_line_block`]
    /// 改变行数时，块内映射管不到的「块尾之下」行号必须按块的行数增量
    /// 整体平移（排序/去重行数不变故无此需求）。`boundary` = 块的最后一
    /// 个原始行号，`delta` 为负即上方净删了行。须在 apply 之后调用
    /// （apply 内部已先行快照，撤销可整体回滚）。
    pub(crate) fn shift_bookmarks_below(&mut self, boundary: usize, delta: isize) {
        if delta == 0 || self.bookmarks.is_empty() {
            return;
        }
        self.bookmarks = self
            .bookmarks
            .iter()
            .map(|&l| {
                if l > boundary {
                    (l as isize + delta).max(0) as usize
                } else {
                    l
                }
            })
            .collect();
    }

    /// 当前行是否位于围栏代码区（含开/闭栏行）。编辑面 Enter 用来屏蔽列表/引用续写。
    ///
    /// 走按行增量缓存：只扫到所问行；此前正文被改动的行之后已被失效钩子截掉。
    pub fn markdown_line_is_code(&self, line: usize) -> bool {
        if line >= self.doc.line_count() {
            return false;
        }
        {
            let cache = self.md_fence_cache.borrow();
            if cache.flags.len() > line {
                return cache.flags[line];
            }
        }
        let (start, initial) = {
            let cache = self.md_fence_cache.borrow();
            (cache.flags.len(), cache.states.last().copied().flatten())
        };
        let owned: Vec<String> = (start..=line).map(|i| self.doc.line_str(i)).collect();
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let (flags, states) = editpad_core::md_edit::code_line_scan(&refs, initial);
        let mut cache = self.md_fence_cache.borrow_mut();
        if cache.flags.len() == start {
            cache.flags.extend(flags.iter().copied());
            cache.states.extend(states);
        }
        cache.flags.get(line).copied().unwrap_or(false)
    }

    /// 块级 Markdown 格式命令：改写触及行，保留行尾；返回是否改动。
    pub fn format_markdown_block(&mut self, op: editpad_core::md_edit::MdBlockOp) -> bool {
        let count = self.doc.line_count();
        let (a, b) = self.touched_lines();
        if a >= count || b >= count {
            return false;
        }
        let owned: Vec<String> = (0..count).map(|i| self.doc.line_str(i)).collect();
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let flags = editpad_core::md_edit::code_line_flags(&refs);
        if op == editpad_core::md_edit::MdBlockOp::CodeBlock {
            return self.format_markdown_code_block(&owned, &flags, a, b, None);
        }
        let start = self.doc.line_to_char(a);
        let end = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            self.doc.text_len()
        };
        let src = self.doc.slice_text(start, end);
        let Some(out) = editpad_core::md_edit::format_lines(&src, op, &flags[a..=b]) else {
            return false;
        };
        let had_selection = self.has_selection();
        let keep = self.cursor;
        let old_cols = self.line_body_without_eol(keep.line).chars().count();
        let new_len = editpad_core::document::split_lines_keep_ending(&out)
            .get(keep.line.saturating_sub(a))
            .map(|seg| editpad_core::trim_line_breaks(seg).chars().count())
            .unwrap_or(old_cols);
        self.replace_region(start, end, &out);
        if !had_selection && keep.line >= a && keep.line <= b {
            let delta = new_len as isize - old_cols as isize;
            let col = (keep.col as isize + delta).max(0) as usize;
            self.cursor = CursorPos {
                line: keep.line,
                col: col.min(self.line_body_without_eol(keep.line).chars().count()),
            };
            self.anchor = None;
            self.ensure_visible();
        }
        true
    }

    /// 围栏代码块命令：完整围栏内去掉开/闭栏；否则把触及行包进足够长的反引号围栏。
    /// 用指定语言包成围栏代码块，或改写已有围栏的语言信息串（空串＝纯文本）。
    pub fn format_markdown_code_block_lang(&mut self, lang: &str) -> bool {
        let count = self.doc.line_count();
        let (a, b) = self.touched_lines();
        if a >= count || b >= count {
            return false;
        }
        let owned: Vec<String> = (0..count).map(|i| self.doc.line_str(i)).collect();
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let flags = editpad_core::md_edit::code_line_flags(&refs);
        self.format_markdown_code_block(&owned, &flags, a, b, Some(lang.trim()))
    }

    /// 围栏代码块命令：完整围栏内去掉开/闭栏；否则把触及行包进足够长的反引号围栏。
    /// `lang = Some(..)` 时不拆围栏：已有围栏只改开栏的信息串，无围栏则用该语言包起来。
    fn format_markdown_code_block(
        &mut self,
        owned: &[String],
        flags: &[bool],
        a: usize,
        b: usize,
        lang: Option<&str>,
    ) -> bool {
        let count = self.doc.line_count();
        let hit = (a..=b).find(|&i| flags.get(i).copied().unwrap_or(false));
        if let Some(line) = hit {
            let mut open = line;
            while open > 0 && flags[open - 1] {
                open -= 1;
            }
            let mut end = line;
            while end + 1 < count && flags[end + 1] {
                end += 1;
            }
            let opener = owned[open].trim_start();
            let marker = opener.chars().next().unwrap_or('`');
            let open_len = opener.chars().take_while(|c| *c == marker).count();
            if let Some(lang) = lang {
                if open_len < 3 {
                    return false;
                }
                let old = &owned[open];
                // 行界全集（CRLF 整体算一个单元，VT/FF/NEL/LS/PS 各算一个）：
                // 旧写法只认 CRLF/LF/CR 三种后缀，开栏行以异体行界收尾时
                // `eol_len=0` ⇒ 改写语言会把开栏行尾丢掉，与下一行代码粘连。
                let eol = line_break_suffix(old);
                let body = &old[..old.len() - eol.len()];
                let run = marker.to_string().repeat(open_len);
                let Some(pos) = body.find(&run) else {
                    return false;
                };
                let keep_end = pos + run.len();
                if body[keep_end..].trim() == lang {
                    return false;
                }
                let mut new_line = String::with_capacity(body.len() + lang.len());
                new_line.push_str(&body[..keep_end]);
                new_line.push_str(lang);
                new_line.push_str(eol);
                let start = self.doc.line_to_char(open);
                let stop = self.doc.line_to_char(open + 1);
                self.replace_region(start, stop, &new_line);
                return true;
            }
            let closer = owned[end].trim();
            let close_len = closer.chars().take_while(|c| *c == marker).count();
            if open_len < 3
                || close_len < open_len
                || !closer.chars().all(|c| c == marker)
                || end <= open
            {
                return false; // 未闭合围栏不猜
            }
            let start = self.doc.line_to_char(open);
            let stop = if end + 1 < count {
                self.doc.line_to_char(end + 1)
            } else {
                self.doc.text_len()
            };
            let inner: String = owned[open + 1..end].concat();
            self.replace_region(start, stop, &inner);
            return true;
        }
        let start = self.doc.line_to_char(a);
        let end = if b + 1 < count {
            self.doc.line_to_char(b + 1)
        } else {
            self.doc.text_len()
        };
        let src = self.doc.slice_text(start, end);
        // 围栏行沿用首行自己的行尾（全集）；首行没有行尾时才退回 LF。
        let eol = match line_break_suffix(&owned[a]) {
            "" => "\n",
            tail => tail,
        };
        let fence = editpad_core::md_edit::fence_for(&src);
        let ends_eol = src
            .chars()
            .next_back()
            .is_some_and(editpad_core::is_line_break);
        let info = lang.unwrap_or("");
        let mut out = format!("{fence}{info}{eol}{src}");
        if !ends_eol {
            out.push_str(eol);
        }
        out.push_str(&fence);
        if ends_eol {
            out.push_str(eol);
        }
        self.replace_region(start, end, &out);
        true
    }

    /// 预览任务框点击：按原始行号与期望状态校验后只改勾选框那一个字符。
    pub fn markdown_toggle_task_at(&mut self, line: usize, expected: bool) -> bool {
        if line >= self.doc.line_count() || self.markdown_line_is_code(line) {
            return false;
        }
        let body = self.line_body_without_eol(line);
        let Some(new_body) = editpad_core::md_edit::task_line_if_expected(&body, expected) else {
            return false;
        };
        let Some((col, _)) = editpad_core::md_edit::task_checkbox(&body) else {
            return false;
        };
        let abs = self.doc.line_to_char(line) + col;
        let ch = new_body.chars().nth(col).unwrap_or('x');
        self.snapshot();
        self.doc.remove_range(abs, abs + 1);
        self.doc.insert(abs, &ch.to_string());
        self.invalidate_highlight_from(abs);
        self.max_cols_stale = true;
        true
    }
}

/// P121：反缩进时剥掉一层行首缩进——优先剥一个 `\t`，否则至多剥
/// `tab_width` 个行首空格（不足一格的零星空格一并收掉）。行首非空白开头时
/// 原样返回。行首若为空白必然是 ASCII（ropey 口径 `\r`/`\n` 是换行单元，
/// 不会出现在行体内），字节切片安全。
///
/// M2/I1：宽度由调用方显式传入；现有唯一调用点传 `step.unwrap_or(TAB_STOP_COLS)`，
/// 与改前 `Option` 的内部判据逐格相同。
pub(crate) fn strip_one_indent_unit(body: &str, tab_width: usize) -> String {
    if let Some(rest) = body.strip_prefix('\t') {
        return rest.to_owned();
    }
    let spaces = body.len() - body.trim_start_matches(' ').len();
    if spaces == 0 {
        return body.to_owned();
    }
    body[spaces.min(tab_width)..].to_owned()
}

/// P124：抽行内第一个带符号十进制整数（跳过前置的非数字字符；
/// `-`/`+` 后必须紧跟数字才算符号）。数值超 i128 时饱和钳制——
/// 长数字串仍保有键、不因溢出丢进「无键」档。
pub(crate) fn extract_leading_int(line: &str) -> Option<i128> {
    let cs: Vec<char> = line.chars().collect();
    let n = cs.len();
    let mut i = 0;
    while i < n {
        let neg = cs[i] == '-';
        let start = if matches!(cs[i], '-' | '+') { i + 1 } else { i };
        if start < n && cs[start].is_ascii_digit() {
            // 带符号累积：负数走饱和减法，溢出时正负各自钳到 MAX/MIN
            let (mut acc, step) = (0i128, |a: i128, d: i128| {
                if neg {
                    a.saturating_mul(10).saturating_sub(d)
                } else {
                    a.saturating_mul(10).saturating_add(d)
                }
            });
            let mut j = start;
            while j < n && cs[j].is_ascii_digit() {
                acc = step(acc, (cs[j] as u8 - b'0') as i128);
                j += 1;
            }
            return Some(acc);
        }
        i = start.max(i + 1);
    }
    None
}

/// P124：词首大写——每个「字母/数字连续段」首字符转大写、段内其余转
/// 小写（Unicode 全量映射；分隔符/空白原样保留）。
pub(crate) fn to_title_case(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut in_word = false;
    for c in src.chars() {
        if c.is_alphanumeric() {
            if in_word {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
                in_word = true;
            }
        } else {
            in_word = false;
            out.push(c);
        }
    }
    out
}

// B9 序号格式化（format_seq_digits / sequence_lines）在 core.rs——
// 对话框确认路径经 `editor::` 共享枢纽消费，与 NumBase/封顶常量同址；
// block_tests 经 `crate::editor::` 路径引用。
