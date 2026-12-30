//! 基于 Rope 的文本文档。
//!
//! M0 阶段只提供最小接口，验证 ropey 的行为并建立测试基线；
//! M2 切换自绘渲染层时，`Document` 将成为编辑器的唯一数据源。

use ropey::Rope;

/// 行尾风格。加载时按全文统计检测主导行尾（P9），
/// 编辑层的回车插入、粘贴归一、退格/删除的 EOL 单元语义都以它为准。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    /// `\n` —— Unix 风格；空文档/无换行文本/平票时的保守默认。
    #[default]
    Lf,
    /// `\r\n` —— Windows 风格。
    CrLf,
    /// 孤立 `\r` —— 经典 Mac 风格（罕见；ropey 默认 `unicode_lines`
    /// 特性把它当行界，编辑器行号与查找坐标同源，仅用于归一化时不再
    /// 制造混合行尾）。
    Cr,
}

impl LineEnding {
    /// 统计文本的主导行尾：CRLF / LF / CR 三种计数，多者胜；
    /// 平票或全文没有换行时回退 [`LineEnding::Lf`]。
    ///
    /// ⚠️ L-21（第 216 轮，用户点单批准）：**按余量早停**——某一风格已经出现
    /// ≥ 4096 次（`EOL_DECISIVE_MIN`）且对第二名胜出 3 倍（`EOL_DECISIVE_RATIO`）
    /// 时即认定判定不再可能翻转，剩余文本不数。达不到门槛就一路数到底，
    /// 那种文件的行为与改前逐字相同（早停前是"整份都要数"）。
    /// 计数与判定与流式侧共用 `EolTally` 这一份实现。
    pub fn detect(text: &str) -> Self {
        let mut tally = EolTally::default();
        tally.feed(text);
        tally.settle()
    }

    /// 该风格对应的换行字符串。
    pub fn newline(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }

    /// 把任意来源文本里的换行（`\r\n`、`\n`、孤立 `\r`）统一改写为本风格。
    /// 粘贴、输入法上屏、按键字符在入文前都经过这里，从源头杜绝混合行尾。
    pub fn normalize(self, text: &str) -> String {
        let target = self.newline();
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    // \r\n 是一个逻辑换行：整体消费，避免改写成两个换行
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    out.push_str(target);
                }
                '\n' => out.push_str(target),
                other => out.push(other),
            }
        }
        out
    }
}

/// 行尾早停的两道门槛（L-21）：换行次数下界，以及它对第二名的倍数。
///
/// 两个条件同时成立才认定"判定已悬殊"。4096 次这个下界保证：在**任何**后续
/// 输入下，第二名要翻盘都得再出现 ≥4096 次同类行界——那已经不是"这份文件
/// 的主导行尾"而是"两份不同来源拼起来的文件"。达不到就一路数到底。
const EOL_DECISIVE_MIN: usize = 4096;
/// 见 [`EOL_DECISIVE_MIN`]。
const EOL_DECISIVE_RATIO: usize = 3;

/// 行尾计数的**唯一**实现（L-21）：`LineEnding::detect`（一次性）与
/// `EolCounter`（流式，开档逐块喂）都走这里。
///
/// 改前这两处是**同一逻辑抄了两遍**——`EolCounter::finish` 的注释还写着
/// "多数判定与 `detect` 逐字一致"，那句是靠人盯的，不是结构保证（本仓第 7 次
/// 撞这个形状）。现在 `detect` 只是"把整份喂进同一个状态机再收尾"。
#[derive(Debug, Default)]
struct EolTally {
    crlf: usize,
    lf: usize,
    cr: usize,
    /// 上一块以 `\r` 结尾：它到底是 CRLF 的一半还是孤立 `\r`，要等下一块裁决
    pending_cr: bool,
    /// 已经判定 ⇒ 后续输入一律忽略（这就是省掉那 0.75 ms/MB 的地方）
    settled: Option<LineEnding>,
}

impl EolTally {
    /// 喂入一段文本（块大小任意、次数任意）。判定已定则 O(1) 返回。
    fn feed(&mut self, text: &str) {
        if self.settled.is_some() {
            return;
        }
        let mut chars = text.chars().peekable();
        // 先裁决上一块悬置的 `\r`
        if self.pending_cr {
            match chars.peek() {
                Some('\n') => {
                    chars.next();
                    self.crlf += 1;
                    self.pending_cr = false;
                }
                Some(_) => {
                    // 孤立 `\r` 定案；当前字符留给下方常规循环处理
                    self.cr += 1;
                    self.pending_cr = false;
                }
                None => return, // 空块：继续悬置
            }
        }
        while let Some(c) = chars.next() {
            match c {
                '\r' => match chars.peek() {
                    Some('\n') => {
                        chars.next();
                        self.crlf += 1;
                    }
                    Some(_) => self.cr += 1,
                    None => {
                        // 块尾：悬置待下块裁决（与整份单遍切分逐字节等价）
                        self.pending_cr = true;
                        return;
                    }
                },
                '\n' => self.lf += 1,
                _ => continue, // 非行界字符不值得做一次判定检查
            }
            // 只在数到行界时检查，且先用下界那条最便宜的判断挡掉绝大多数
            if self.is_decisive() {
                self.settled = Some(self.majority());
                return;
            }
        }
    }

    /// 收尾：把悬置的 `\r` 定案后取多数。与 [`Self::feed`] 的早停判定同一条式子。
    fn settle(&mut self) -> LineEnding {
        if let Some(done) = self.settled {
            return done;
        }
        if self.pending_cr {
            self.cr += 1;
            self.pending_cr = false;
        }
        let v = self.majority();
        self.settled = Some(v);
        v
    }

    /// 多数判定（平票与"整份没有换行"都回退 LF）。`feed` 的早停与 `settle`
    /// 共用这一份，两者不可能各说一套。
    fn majority(&self) -> LineEnding {
        let (crlf, lf, cr) = (self.crlf, self.lf, self.cr);
        if crlf > lf && crlf > cr {
            LineEnding::CrLf
        } else if cr > lf {
            LineEnding::Cr
        } else {
            LineEnding::Lf
        }
    }

    /// 是否已"悬殊到不必再数"：某一种 ≥ [`EOL_DECISIVE_MIN`] 且 ≥ 第二名的
    /// [`EOL_DECISIVE_RATIO`] 倍。
    fn is_decisive(&self) -> bool {
        let [mut top, mut second] = [0usize, 0usize];
        for n in [self.crlf, self.lf, self.cr] {
            if n > top {
                second = top;
                top = n;
            } else if n > second {
                second = n;
            }
        }
        top >= EOL_DECISIVE_MIN && top >= second.saturating_mul(EOL_DECISIVE_RATIO)
    }
}

/// 流式行尾计数器：开档按块喂入，判定一旦悬殊就停止计数。
#[derive(Debug, Default)]
pub struct EolCounter(EolTally);

impl EolCounter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 推送一段解码后的文本（块大小任意、次数任意）。
    pub fn push(&mut self, text: &str) {
        self.0.feed(text);
    }

    /// 文本推送完毕，取主导行尾（多数判定与 [`LineEnding::detect`] 共用
    /// `EolTally` 这一份实现，结构上不可能分叉）。
    pub fn finish(mut self) -> LineEnding {
        self.0.settle()
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    rope: Rope,
    /// 主导行尾（P9）：`from_str` 时自动检测；编辑层用它统一换行语义。
    eol: LineEnding,
}

impl Document {
    pub fn new() -> Self {
        Self {
            rope: Rope::new(),
            eol: LineEnding::Lf,
        }
    }

    // clippy 豁免：与 std::str::FromStr::from_str 同名易混——但此处解析
    // 不可失败，FromStr 无从实现（需要 Err 类型），保留固有方法。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            eol: LineEnding::detect(text),
        }
    }

    /// 用已建好的 rope 与行尾组装文档。
    ///
    /// crate 内流式加载（P19）专用：rope 由 `RopeBuilder` 增量构建
    /// （全程只有 rope 一份正文），行尾由 [`EolCounter`] 跨块统计后传入。
    #[allow(dead_code)]
    pub(crate) fn from_parts(rope: Rope, eol: LineEnding) -> Self {
        Self { rope, eol }
    }

    /// 文档的主导行尾（编辑层据此归一插入文本、按 EOL 单元删除）。
    pub fn line_ending(&self) -> LineEnding {
        self.eol
    }

    /// 字符数（Unicode scalar 单位，与 ropey 一致）。
    pub fn text_len(&self) -> usize {
        self.rope.len_chars()
    }

    /// 字节数（UTF-8 编码口径，rope 根节点缓存，O(1)）。
    /// P31 心跳的大小节流按真实字节判——字符 ×3 的启发式会低估
    /// 4 字节 emoji 文档，这里不给启发式留误差空间。
    pub fn text_len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    /// 行数（末尾有换行时，换行后的空行也算一行，与多数编辑器一致）。
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn insert(&mut self, char_idx: usize, text: &str) {
        self.rope.insert(char_idx, text);
    }

    /// 删除 `[start_char, end_char)` 区间。
    pub fn remove_range(&mut self, start_char: usize, end_char: usize) {
        self.rope.remove(start_char..end_char);
    }

    /// UTF-8 字节偏移是否落在字符边界上（含 0 与文末）。
    ///
    /// ropey 的 `byte_to_char` 对字符内部的偏移会向下取整到该字符起点，
    /// 因此「转回字节仍是原值」当且仅当偏移本来就在字符边界上。
    /// 快照增量重放（`snapshot_delta::apply_delta`）用它挡坏偏移，
    /// 避免把字节下标直接喂给按字符计数的编辑原语。
    pub fn is_char_boundary(&self, byte_idx: usize) -> bool {
        if byte_idx > self.rope.len_bytes() {
            return false;
        }
        self.rope.char_to_byte(self.rope.byte_to_char(byte_idx)) == byte_idx
    }

    /// 用 UTF-8 字节区间 `[start, end)` 的 `insert` 替换正文（快照增量重放用）。
    ///
    /// 越界、倒序或任一端不在字符边界时返回 `false` 且不改文档；
    /// 行尾元数据（`eol`）不动——增量只承载正文，与快照正文恒为 UTF-8 同口径。
    pub fn replace_byte_range(&mut self, start: usize, end: usize, insert: &str) -> bool {
        if start > end || end > self.rope.len_bytes() {
            return false;
        }
        if !self.is_char_boundary(start) || !self.is_char_boundary(end) {
            return false;
        }
        let cs = self.rope.byte_to_char(start);
        let ce = self.rope.byte_to_char(end);
        if ce > cs {
            self.rope.remove(cs..ce);
        }
        if !insert.is_empty() {
            self.rope.insert(cs, insert);
        }
        true
    }

    pub fn to_text(&self) -> String {
        // L-17：按 `len_bytes` 预留一次，再逐块 `push_str`。改前走
        // `Rope::to_string()`（`Display` 那条 `to_string` 不预留容量），50MB
        // 文档实测 26.6 ms → 13.4 ms，过程中也不再出现「旧块＋翻倍新块」
        // 那一段额外峰值。正则档每次扫描都要付这份拷贝（见
        // `crate::find_all_regex_document`），所以这份账值得还。
        let mut out = String::with_capacity(self.rope.len_bytes());
        for chunk in self.rope.chunks() {
            out.push_str(chunk);
        }
        out
    }

    /// 按底层存储块零拷贝迭代正文。流式查找（P10）与将来的分块保存
    /// （P19）都以此为基础设施——不产生全文 String，内存峰值与文档大小无关。
    pub fn chunks(&self) -> impl Iterator<Item = &str> {
        self.rope.chunks()
    }

    /// 按**字符区间**零拷贝迭代底层存储块（P398：选区统计）。
    ///
    /// 与 [`Self::chunks`] 同源，只是先按字符下标换成字节下标再切一片——
    /// 选区跨 50 MB 时不必先物化一份 String。越界与倒序在这里夹紧（ropey 的
    /// slice 越界会 panic），调用方不必各写一份钳制。
    pub fn chunks_in_chars(&self, start: usize, end: usize) -> impl Iterator<Item = &str> + '_ {
        let len = self.rope.len_chars();
        let start = start.min(len);
        let end = end.min(len).max(start);
        let sb = self.rope.char_to_byte(start);
        let eb = self.rope.char_to_byte(end);
        self.rope.byte_slice(sb..eb).chunks()
    }

    /// 取第 `line` 行（0 起）的文本——将来虚拟化渲染按行取数的雏形：
    /// 只碰可见行，成本与全文大小无关。
    ///
    /// ⚠️ **行号越界是 panic，不是空串**（实测 ropey 1.6.1 `Rope::line`，钉在
    /// `out_of_range_line_str_panics_while_len_chars_gives_zero`）。"越界给空串"那条口径
    /// 属于 app 侧夹紧过的 `EditorCore::line_text`，不属于这里——调用方要么自己限界，
    /// 要么先用 `line_count()` 判（P146 在 `ReplaceCurrentRegex` 那道闸就是为此）。
    pub fn line_str(&self, line_idx: usize) -> String {
        self.rope.line(line_idx).to_string()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    /// 两份文档**共同的开头**有多长，返回第一处不同的字符下标（按字符计）。
    /// 两串逐字节相同、或一方是另一方的前缀时，返回较短那方的字符长度。
    ///
    /// 给 undo/redo 用：正文整体换成历史快照时，只要开头那段字节完全相同，
    /// 那一段的高亮检查点就仍然有效（app 层 `EditorCore::undo` 据此将失效
    /// 点从第 0 行挪到真正的改动点）。成本 **O(共同前缀)**、与文档总长无关；
    /// 快路按存储块整段 `memcmp`，只在真正不同的那一块里逐字节定位。
    ///
    /// ⚠️ 判据是**字节**相同，不是"行数没变"：字节相同 ⇒ 字符相同 ⇒ 行界
    /// 与语法解析状态链逐格相同（UTF-8 自同步，前缀里的字节序列一致时字符
    /// 边界也一致，故返回的下标在两份文档里都落在合法字符边界上）。
    pub fn first_diff_char(&self, other: &Document) -> usize {
        let mut ait = self.rope.chunks();
        let mut bit = other.rope.chunks();
        let mut ac = ait.next();
        let mut bc = bit.next();
        let mut aoff = 0usize;
        let mut boff = 0usize;
        let mut pos = 0usize; // 已确认相同的字节数
        while let (Some(a), Some(b)) = (ac, bc) {
            // ⚠️ 必须**先转字节再切**：两块的剩余长度不等时，`min(len)` 那个
            // 切点可能落在较长一方的多字节字符中间，按 `&str` 切会直接 panic
            // （全量池里的三条 undo 模糊对拍用例就是这么逮到的）。
            let (ab, bb) = (&a.as_bytes()[aoff..], &b.as_bytes()[boff..]);
            let n = ab.len().min(bb.len());
            if ab[..n] == bb[..n] {
                pos += n;
                aoff += n;
                boff += n;
                if aoff == a.len() {
                    ac = ait.next();
                    aoff = 0;
                }
                if boff == b.len() {
                    bc = bit.next();
                    boff = 0;
                }
                continue;
            }
            // 唯一会逐字节走的一段：至多一块
            let k = (0..n).find(|&i| ab[i] != bb[i]).expect("上面已判不等");
            return self.rope.byte_to_char(pos + k);
        }
        // 一方是另一方的前缀：较短那方的末尾字节在较长那方里同样是字符边界
        let tail = pos.min(self.rope.len_bytes()).min(other.rope.len_bytes());
        self.rope.byte_to_char(tail)
    }

    /// 两份文档**公共后缀的起点**在各自里的**字符**下标 `(self 侧, other 侧)`：
    /// 从各自返回的下标起到文末，两边逐字符相同。
    ///
    /// 与 [`Self::first_diff_char`] 成对使用：差异扫描的两端都用块级比较收敛，
    /// 中间那一小窗才是需要逐行对齐的部分。
    ///
    /// 为什么二分而不是从文末倒着走：ropey 的 `Chunks` 不是
    /// `DoubleEndedIterator`，反向逐块迭代要自己造轮子；而"末尾 M 个字符是否
    /// 相同"对 M 单调 ⇒ 二分 O(log) 轮，每轮的 `RopeSlice` 相等在第一处不同
    /// 就短路 ⇒ 总功几何级数收敛到 O(公共后缀)＋O(差异那一段)。
    ///
    /// 按**字符**而不是字节切，还顺手消掉了一整类 panic：字节偏移可以落在
    /// 多字节字符中间（`byte_to_char` 那种坑），字符下标则永远落在边界上，
    /// 可以直接喂 [`Self::char_to_line`]。
    ///
    /// 一方是另一方的前缀（含两边完全相同）时，短的那侧返回 0：那是
    /// **保守上界**（真正的最后一处不同不会比它更靠后），调用方按行取窗
    /// 只会多看、不会少看。
    pub fn suffix_align_chars(&self, other: &Document) -> (usize, usize) {
        let (alen, blen) = (self.rope.len_chars(), other.rope.len_chars());
        let cap = alen.min(blen);
        let (mut lo, mut hi) = (0usize, cap);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            let a = self.rope.slice(alen - mid..alen);
            let b = other.rope.slice(blen - mid..blen);
            if a == b {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        (alen - lo, blen - lo)
    }

    /// 与另一文档做内容相等比较（P38 撤销回基线判定用）：长度不等直接
    /// 短路；等长时按底层存储块逐字节比对（ropey 的块级 ==，memcmp 量级），
    /// 全程无全文 String 分配。行尾元数据一并参与——编辑层虽不会原地
    /// 改写它，但「同文不同尾」的两个文档不应视为同一状态。
    pub fn content_eq(&self, other: &Document) -> bool {
        self.eol == other.eol && self.rope == other.rope
    }

    // ---------- 行列 <-> 字符偏移换算（自绘编辑器的定位基础） ----------

    /// 第 `line_idx` 行首字符的全文字符偏移。
    pub fn line_to_char(&self, line_idx: usize) -> usize {
        self.rope.line_to_char(line_idx)
    }

    /// 全文字符偏移所在的行号。
    pub fn char_to_line(&self, char_idx: usize) -> usize {
        self.rope.char_to_line(char_idx)
    }

    /// 全文字符偏移 → UTF-8 字节偏移（原生 str 搜索结果换算回字符
    /// 口径用；`char_idx` 越界时夹到文末，与 `line_to_char` 同口径）。
    pub fn char_to_byte(&self, char_idx: usize) -> usize {
        self.rope.char_to_byte(char_idx.min(self.rope.len_chars()))
    }

    /// UTF-8 字节偏移 → 全文字符偏移（要求 `byte_idx` 落在字符边界，
    /// 调用方保证；`match_indices`/词边界锚点天然满足）。
    pub fn byte_to_char(&self, byte_idx: usize) -> usize {
        self.rope.byte_to_char(byte_idx)
    }

    /// 取 `[start, end)` 字符偏移区间的文本（选区读取用）。
    pub fn slice_text(&self, start_char: usize, end_char: usize) -> String {
        self.rope.slice(start_char..end_char).to_string()
    }

    /// 第 `line_idx` 行的字符数（含行尾换行符，若有）。
    pub fn line_len_chars(&self, line_idx: usize) -> usize {
        self.rope.line(line_idx).len_chars()
    }

    /// 第 `line_idx` 行**不含行尾换行符**的字符数（P284）。
    ///
    /// 与 [`Self::line_str`] 再走一遍 [`trim_line_breaks`] 后数字符完全等价，
    /// 但**不扫全行**：ropey 一行的行尾只可能是**一个**行界单元（`\r\n` 配对，
    /// 或 [`crate::search::LINE_BREAK_CHARS`] 里的单个字符，末行可以没有），
    /// 所以从行末往回数最多看两个字符就够。长行文档（单行日志/压缩文件）里
    /// 这是每帧"这行有多少字符"从 O(行长) 变成常数的关键。
    /// ⚠️ 全集里那五个异体字符（VT/FF/NEL/LS/PS）**同样是行尾**——旧注释写的
    /// 「行尾只可能是 `\n` / `\r\n` / `\r` / 空」是假的，它让以 FF 结尾的行
    /// 多算 1 列，而本函数是 app 侧约 70 处列夹紧（End 键、点击、选区）唯一的
    /// 长度来源（`EditorCore::line_display_len`）。
    /// 行号越界返回 0。⚠️ 这句**不**推广到 [`Document::line_str`]——那边越界是 panic
    /// （原注释写的"与 `line_str` 的空串口径一致"是假的，见
    /// `out_of_range_line_str_panics_while_len_chars_gives_zero`）。
    pub fn line_body_len_chars(&self, line_idx: usize) -> usize {
        if line_idx >= self.rope.len_lines() {
            return 0;
        }
        let line = self.rope.line(line_idx);
        let mut end = line.len_chars();
        if end > 0 {
            match line.char(end - 1) {
                // CRLF 是唯一"两个字符一个行界单元"的形态：剥掉 `\n` 之后
                // 还要回头看一眼，才可能再剥掉那个 `\r`。
                '\n' => {
                    end -= 1;
                    if end > 0 && line.char(end - 1) == '\r' {
                        end -= 1;
                    }
                }
                // 其余行界（孤立 `\r` 与 VT/FF/NEL/LS/PS）都是单字符，剥一次。
                c if crate::search::is_line_break(c) => end -= 1,
                _ => {}
            }
        }
        end
    }

    /// 从 `char_idx`（含）向后的字符迭代器（第 61 轮括号匹配用；
    /// 零拷贝——rope 叶片级迭代，不产生全文 String）。
    /// 注：ropey 1.6 的 Chars 不支持 DoubleEndedIterator，反向扫描由
    /// app 层分块切片实现（见 EditorCore 的括号匹配）。
    pub fn chars_from(&self, char_idx: usize) -> impl Iterator<Item = char> + '_ {
        self.rope.chars_at(char_idx.min(self.rope.len_chars()))
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

/// P322（功能队列①）：把一段**多行**文本的整体缩进平移到 `target_indent`。
///
/// 规则一句话能说清：拿粘贴块**第一条非空行**的行首空白当基准，与目标行的行首空白
/// 比——谁是谁的前缀就按那段差值平移（目标更深就补、更浅就剥）；两者互不为前缀
/// （块用制表符、目标行用空格这类混合）⇒ **原样返回**。那种情况下"该平移多少"
/// 没有定义，硬取一个数字就是在改坏用户粘进来的内容。
///
/// 三条刻意的边界：
/// - 空行与纯空白行一律不动——给它们补缩进只会粘出一片行尾空白；
/// - 行数 < 2 原样返回——单行没有相对结构可对齐；
/// - 行尾（LF / CRLF / CR，含混用）逐字节留在原处，本函数只动每行的行首空白。
pub fn align_paste_indent(text: &str, target_indent: &str) -> String {
    let lines = split_lines_keep_ending(text);
    if lines.len() < 2 {
        return text.to_owned();
    }
    // 基准缩进 = 第一条非空行的行首空白（块首是空行就往后找）
    let mut source: Option<&str> = None;
    for line in &lines {
        let (body, _) = split_line_ending(line);
        if body.trim().is_empty() {
            continue;
        }
        source = Some(leading_whitespace(body));
        break;
    }
    let Some(source) = source else {
        return text.to_owned(); // 整块都是空白行，没有基准可谈
    };
    // 补：目标是源的延长；剥：源是目标的延长。宽度一律按**字符**算——
    // 全角空格这类 3 字节空白按字节差会剥错位数。
    let (pad, strip) = if let Some(pad) = target_indent.strip_prefix(source) {
        (pad, 0usize)
    } else if source.starts_with(target_indent)
        && source.chars().count() > target_indent.chars().count()
    {
        ("", source.chars().count() - target_indent.chars().count())
    } else {
        return text.to_owned(); // 互不为前缀 ⇒ 平移量无定义，不动内容
    };
    if pad.is_empty() && strip == 0 {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + lines.len() * pad.len());
    for line in &lines {
        let (body, ending) = split_line_ending(line);
        if body.trim().is_empty() {
            out.push_str(line);
            continue;
        }
        if pad.is_empty() {
            out.push_str(drop_leading_whitespace(body, strip));
        } else {
            out.push_str(pad);
            out.push_str(body);
        }
        out.push_str(ending);
    }
    out
}

/// 读侧切行的**唯一**判据：按 [`crate::search::LINE_BREAK_CHARS`] 全集切，`\r\n` 当一个单元
/// 消费，**行尾留在每段里**。
///
/// 定案 R-11「读按全集、写按三种」：编辑器底下的 ropey（`unicode_lines`）把 VT/FF/NEL/LS/PS
/// 也当行界，所以任何「读方向」的切行都要与它同源，否则同一篇正文在编辑器里是 N 行、在预览里
/// 是一段。写侧（`LineEnding::normalize`、`split_line_ending`、`EolTally`）刻意仍只认三种：
/// 异体行界字符是用户文件里的**数据**，改写它＝静默变更内容。
///
/// 粘贴对齐把每段的原行尾逐字节回吐（`split_line_ending` 认不出的异体行尾就留在正文里一起回去）
/// ⇒ 这里的判据只改变**在哪儿切**，不改变任何字节。
///
/// 末段规则：文本以行界收尾时**不**多切一个空段（P322 那条"不许多切幻影行"的契约原样保留）；
/// 需要幻影末行的调用方自己补一格（见 `crate::markdown::split_lines`）。
pub fn split_lines_keep_ending(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let unit = if c == '\r' {
            let crlf = matches!(chars.peek(), Some((j, '\n')) if *j == i + 1);
            if crlf {
                chars.next();
            }
            if crlf {
                2
            } else {
                1
            }
        } else if crate::search::is_line_break(c) {
            c.len_utf8()
        } else {
            continue;
        };
        out.push(&text[start..i + unit]);
        start = i + unit;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// 一行拆成「内容 + 行尾」，CRLF 优先——与 [`split_lines_keep_ending`] 同一份口径。
fn split_line_ending(line: &str) -> (&str, &str) {
    if let Some(body) = line.strip_suffix("\r\n") {
        return (body, "\r\n");
    }
    if let Some(body) = line.strip_suffix('\n') {
        return (body, "\n");
    }
    if let Some(body) = line.strip_suffix('\r') {
        return (body, "\r");
    }
    (line, "")
}

/// 剥掉一行末尾的**一个**行界单元（全集见 [`crate::search::LINE_BREAK_CHARS`]）。
///
/// 「读的方向」唯一的剥行尾实现：ropey 的一行只可能以一个行界单元结尾，所以这里
/// 不写成 `trim_end_matches(['\n','\r'])` 那种反复剥的形式——那种写法既漏掉
/// VT/FF/NEL/LS/PS 五个异体行界，又把「最多剥两个字符」这条依据藏在了调用点
/// （本仓第 6 次口径分叉：`Document::line_body_len_chars`、`EditorCore::line_text`、
/// 高亮取线、结果面板摘录原先各写一遍）。
///
/// ⚠️ 写侧（[`LineEnding::normalize`]、`split_line_ending`）刻意只认 `\r\n` /
/// `\n` / 孤立 `\r` 三种：异体行界字符是用户文件里的**数据**，改写它＝静默变更
/// 内容（定案 R-11「读按全集、写按三种」）。
pub fn trim_line_breaks(line: &str) -> &str {
    let Some(last) = line.chars().next_back() else {
        return line;
    };
    if !crate::search::is_line_break(last) {
        return line;
    }
    let body = &line[..line.len() - last.len_utf8()];
    // CRLF 是唯一「两个字符一个行界单元」的形态：剥掉 `\n` 后再看一眼那个 `\r`
    if last == '\n' && body.ends_with('\r') {
        return &body[..body.len() - 1];
    }
    body
}

/// 行首空白段（调用方保证 `body` 非空白行；全空白时返回整段，无害）。
fn leading_whitespace(body: &str) -> &str {
    let end = body
        .find(|c: char| !c.is_whitespace())
        .unwrap_or(body.len());
    &body[..end]
}

/// 剥掉最多 `n` 个前导空白字符：不足就只剥到第一个非空白字符为止——
/// 绝不越过内容（"  x" 剥 4 个得 "x"，不是把 "x" 也吃掉）。
fn drop_leading_whitespace(body: &str, n: usize) -> &str {
    let ws = body.chars().take_while(|c| c.is_whitespace()).count();
    let at = n.min(ws);
    body.char_indices()
        .nth(at)
        .map(|(i, _)| &body[i..])
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// B12 配套：`suffix_align_chars` 与"从尾部逐字符退"的朴素口径必须逐格同值，
    /// 覆盖两串相同／一方是另一方前缀／交界落在多字节字符里／行尾不同。
    #[test]
    fn suffix_align_chars_matches_a_naive_tail_scan() {
        let cases: &[(&str, &str)] = &[
            ("", ""),
            ("abc", "abc"),
            ("abc", "abd"),
            ("abc", "abcd"),
            ("abcd", "abc"),
            ("keep\ngone\nkeep2\n", "keep\nkeep2\n"),
            ("一\n二\n三\n", "一\n二\n三\n四\n"),
            ("\u{1F680}b", "\u{1F680}c"),
            ("a\r\nb", "a\r\nc"),
            (
                "same prefix, different tail!",
                "same prefix, different tail?",
            ),
        ];
        for (x, y) in cases {
            let a = Document::from_str(x);
            let b = Document::from_str(y);
            let ac: Vec<char> = x.chars().collect();
            let bc: Vec<char> = y.chars().collect();
            let mut m = 0usize;
            while m < ac.len() && m < bc.len() && ac[ac.len() - 1 - m] == bc[bc.len() - 1 - m] {
                m += 1;
            }
            let want = (ac.len() - m, bc.len() - m);
            assert_eq!(a.suffix_align_chars(&b), want, "{x:?} vs {y:?}");
            assert_eq!(
                b.suffix_align_chars(&a),
                (want.1, want.0),
                "反向必须对称：{x:?}/{y:?}"
            );
        }
    }

    /// 同一份文本、不同 rope 叶片形状（编辑拼出来的 vs 一次性 from_str），
    /// 后缀对齐的结果必须一致——否则它就是"按第 k 块 vs 第 k 块"那种写法。
    #[test]
    fn suffix_align_chars_is_independent_of_chunk_layout() {
        let base = "line one\nline two\nline three\n";
        let a = Document::from_str(base);
        let mut built = Document::from_str("line one\n");
        built.insert(9, "line two\nline three\n");
        assert_eq!(built.to_text(), base, "夹具自证：两种构造内容相同");
        let b = Document::from_str("line one\nline TWO\nline three\n");
        assert_eq!(
            built.suffix_align_chars(&b),
            a.suffix_align_chars(&b),
            "对齐结果不能取决于叶片怎么切"
        );
    }

    /// P304：`first_diff_char` 是"撤销只作废改动点之后"那步的地基，逐格钉住：
    /// 两串相同／一方是另一方的前缀／中间不同／交界处在多字节字符里／
    /// **两份 rope 的块边界不对齐**（编辑后 rope 会重排叶片——这是最容易
    /// 写成"逐块比第 k 块 vs 第 k 块"的地方，必须按绝对偏移对齐）。
    #[test]
    fn first_diff_char_aligns_across_uneven_chunk_bounds() {
        let cases: &[(&str, &str, usize)] = &[
            ("", "", 0),
            ("", "x", 0),
            ("abc", "abc", 3),
            ("abc", "abd", 2),
            ("abc", "abcd", 3),
            ("abcd", "abc", 3),
            ("中x", "中y", 1),
            ("中x", "文x", 0),
            ("\u{1F680}\u{1F680}b", "\u{1F680}\u{1F680}c", 2),
            ("a\r\nb", "a\nb", 1),
            // ⚠️ 两串字节长度不等、且切点（=较短者的长度）落在较长一方的
            // 多字节字符中间：这一格专门钉"先转字节再切"那句——按 `&str`
            // 切会 panic，而模糊对拍用例曾真的 panic 过。
            ("中文a", "中x", 1),
            ("中x", "中文a", 1),
        ];
        for (x, y, want) in cases {
            let a = Document::from_str(x);
            let b = Document::from_str(y);
            assert_eq!(a.first_diff_char(&b), *want, "{x:?} vs {y:?}");
            assert_eq!(b.first_diff_char(&a), *want, "反向必须同值：{x:?}/{y:?}");
        }

        // 块边界不对齐：5000 行文档在第 4000 行中间插一个字符，
        // 编辑后的 rope 叶片与原树不再逐块对齐，共同前缀必须精确等于插入点。
        let text = "line\n".repeat(5_000);
        let before = Document::from_str(&text);
        let mut after = Document::from_str(&text);
        let at = after.line_to_char(4_000) + 2;
        after.insert(at, "Z");
        assert_eq!(before.first_diff_char(&after), at, "插入点之前逐字符相同");
        assert_eq!(after.first_diff_char(&before), at, "反向同值");
        // 同一形状的不对齐，但正文是多字节 ⇒ 块边界落点与字符边界互相错开
        let cjk = "中文行\n".repeat(3_000);
        let cbefore = Document::from_str(&cjk);
        let mut cafter = Document::from_str(&cjk);
        let cat = cafter.line_to_char(2_500) + 1;
        cafter.insert(cat, "Z");
        assert_eq!(
            cbefore.first_diff_char(&cafter),
            cat,
            "多字节正文＋块不对齐"
        );
        assert_eq!(cafter.first_diff_char(&cbefore), cat, "反向同值");
        assert_eq!(
            before.first_diff_char(&before),
            before.text_len(),
            "同一份文档 ⇒ 差异落在末尾"
        );
    }

    /// L-21（第 216 轮）：早停**真的停**——决定性前缀之后的尾段一颗都不该数。
    /// 判据用计数器的读数本身（`lf == 0`），比"扫了多少字节"这种仪表更硬：
    /// 尾段有 5 万颗 `\n`，只要数过就一定看得见。
    #[test]
    fn eol_early_stop_leaves_the_tail_uncounted() {
        let text = format!("{}\n{}", "a\r\n".repeat(5_000), "b\n".repeat(50_000));
        let mut t = EolTally::default();
        t.feed(&text);
        let v = t.settle();
        assert_eq!(v, LineEnding::CrLf, "前缀已悬殊 ⇒ 判定取 CRLF");
        assert_eq!(t.lf, 0, "尾段那 5 万颗 LF 一颗都不该数（早停没生效）");
        assert_eq!(t.crlf, 4096, "应当在刚够悬殊的那一颗收工，不该数完 5000 颗");

        // 流式侧同一条性质：按 64 字节一块喂，也要在 4096 颗 CRLF 处停住
        let mut c = EolCounter::new();
        for chunk in text.as_bytes().chunks(64) {
            c.push(std::str::from_utf8(chunk).unwrap());
        }
        assert_eq!(c.finish(), LineEnding::CrLf);
    }

    /// L-21：不到"悬殊"就**不许**早停——此时必须数完全程，判定与改前逐字相同。
    ///
    /// ⚠️ 关键的一点（本轮被自己的测试纠正）：**悬殊与否是拿"已数过的部分"比的**。
    /// 所以"前 5000 行 CRLF、后 3000 行 LF"这种**分段排列**的文件会在第 4096 颗
    /// 就停（那时第二名还是 0，比值当然悬殊）——那正是 [`eol_early_stop_can_flip_a_two_source_file`]
    /// 钉住的那笔取舍。真正"不到悬殊"的是**交错**排列的混合文件：两种行界一起长，
    /// 谁都不到对方的 3 倍 ⇒ 一路数到底，答案与改前逐字相同。
    #[test]
    fn eol_stops_only_when_both_thresholds_are_met() {
        // ① 交错、比值不够悬殊：各 5000 颗 ⇒ 谁也没到对方的 3 倍 ⇒ 必须数完
        let mut interleaved = String::new();
        for _ in 0..5_000 {
            interleaved.push_str("a\r\nb\n");
        }
        let mut t = EolTally::default();
        t.feed(&interleaved);
        assert_eq!(
            t.settle(),
            LineEnding::Lf,
            "5000 对 5000 打平 ⇒ 回退 LF（平票口径未变）"
        );
        assert_eq!(t.crlf, 5_000, "不悬殊时该数到尾，实际只数了 {}", t.crlf);
        assert_eq!(t.lf, 5_000, "同上：LF 也该数满");

        // ② 悬殊但没到下界：交错到 1000 对（比值够不了，下界也没到）⇒ 数完
        let mut small = String::new();
        for _ in 0..1_000 {
            small.push_str("a\r\nb\nb\n");
        }
        let mut s = EolTally::default();
        s.feed(&small);
        assert_eq!(s.settle(), LineEnding::Lf, "LF 2000 > CRLF 1000");
        assert_eq!(s.crlf, 1_000, "没到下界时不许停");
        assert_eq!(s.lf, 2_000, "没到下界时不许停");

        // ③ 下界的另一侧：同一种行界连着来 ⇒ 恰好在第 4096 颗收工，
        //    后面再有多半篇同风格的也不数
        let edge = "a\r\n".repeat(9_096);
        let mut e = EolTally::default();
        e.feed(&edge);
        let _ = e.settle();
        assert_eq!(
            e.crlf, 4_096,
            "到界即停：不该把 9096 颗都数完（实际 {}",
            e.crlf
        );
    }

    /// L-21：流式与一次性**必须同源同值**——改前这是两份抄一遍的计数循环
    /// （注释还写着"逐字一致"，那是靠人盯的）。任何块大小、任何切点（含
    /// 恰好落在 `\\r\\n` 中间）都不许让两者分叉，早停也一样。
    #[test]
    fn eol_counter_matches_detect_at_every_chunk_size() {
        let cases = [
            "a\r\nb\nc\rd\n".to_owned(),
            "中文\r\n文\rc\n".to_owned(),
            "\r\n".to_owned(),
            "\r".to_owned(),
            "no breaks at all".to_owned(),
            // 过了早停下界的：一次性与分块都必须给出同一个答案
            "a\r\n".repeat(5_000) + &"b\n".repeat(50_000),
            "a\r\n".repeat(5_000),
            "a\n".repeat(5_000) + &"b\r\n".repeat(3_000),
        ];
        for text in &cases {
            let want = LineEnding::detect(text);
            // 按字符边界切块：块长 1/2 时切点会落在 `\r` 与 `\n` 中间，
            // 正是悬置裁决那条路；4096 那档则会跨过早停点。
            for size in [1usize, 2, 3, 40, 4_096] {
                let mut c = EolCounter::new();
                let mut buf = String::new();
                for ch in text.chars() {
                    buf.push(ch);
                    if buf.chars().count() >= size {
                        c.push(&buf);
                        buf.clear();
                    }
                }
                if !buf.is_empty() {
                    c.push(&buf);
                }
                assert_eq!(c.finish(), want, "{text:?} 按 {size} 字符切块分叉");
            }
        }
    }

    /// L-21：**明写的取舍**——早停会把"两份不同来源拼成的文件"的判定从
    /// "全文多数"改成"前缀多数"。这条测试把它钉成一个已知事实，而不是
    /// 等某天有人当 bug 修掉。门槛比值 3 ⇒ 前 4096 颗 CRLF 后哪怕全篇反向，
    /// 翻盘也需要对手再出现 ≥4096 颗同类——那已经是拼接文件而不是杂散混合。
    #[test]
    fn eol_early_stop_can_flip_a_two_source_file() {
        let text = format!("{}{}", "a\r\n".repeat(20_000), "b\n".repeat(20_000));
        // 全文口径（改前的算法，这里手算一份当参照）：CRLF 与 LF 打平 ⇒ 回退 LF
        assert_eq!(text.matches("\r\n").count(), 20_000);
        assert_eq!(text.matches("\n").count(), 40_000); // CRLF 里也含 \n
        assert_eq!(LineEnding::detect(&text), LineEnding::CrLf, "早停口径");
        // 同一份文件按流式喂也是同一个答案（两处共用一份实现，不许分叉）
        let mut c = EolCounter::new();
        for chunk in text.as_bytes().chunks(4_096) {
            c.push(std::str::from_utf8(chunk).unwrap());
        }
        assert_eq!(c.finish(), LineEnding::CrLf);
    }

    #[test]
    fn line_body_len_chars_matches_the_stream_scanned_body_on_every_ending() {
        // P284 的对拍：`line_body_len_chars` 只看行末两个字符，参照口径必须是
        // **另一套真不同的实现**——这里用 `for_each_line`（逐字符流扫描）取该行
        // 第一个分段再数字符。旧参照写的是 `trim_end_matches(['\n','\r'])`，
        // 与本函数**同一个盲区**（都只认 \n/\r），所以异体行界那几格永远照不出
        // （第 242 轮量出来的：以 FF 结尾的行多算 1 列，而它是 app 侧约 70 处
        // 列夹紧唯一的长度来源）。
        let cases = [
            ("a\r\nbb\ncc", "CRLF 开头 + LF + 末行无换行"),
            ("plain\n", "全 LF"),
            (
                "one\rtwo\r\n",
                "混 CR 与 CRLF（ropey 里 \\r 本身也是行分隔）",
            ),
            ("no trailing newline", "整个文档无换行"),
            ("", "空文档"),
            ("\n\n", "只有两个空行"),
            ("中文字\ttab\nemoji 🚀 end\r\n", "宽字符 / Tab / emoji"),
            ("x\n\ny", "中间夹空行"),
            ("a\u{000B}b\u{000C}c\n", "VT 与 FF 分行（经典分页文本）"),
            (
                "中\u{2028}文\u{2029}x\u{0085}",
                "LS / PS 混排，末行以 NEL 收尾",
            ),
            ("x\r\ru", "两个孤立 CR 中间夹一个空行"),
            ("\u{0085}alone", "NEL 开头：第一行正文为空"),
            ("a\u{000C}", "FF 结尾且是整个文档的末行"),
        ];
        for (text, label) in cases {
            let doc = Document::from_str(text);
            for i in 0..doc.line_count() {
                let fast = doc.line_body_len_chars(i);
                let raw = doc.line_str(i);
                let mut first: Option<String> = None;
                crate::search::for_each_line(&raw, |_, seg| {
                    // 只取**第一个**分段：Some("") 也算取到了（整行只有一个行界时）
                    if first.is_none() {
                        first = Some(seg.to_owned());
                    }
                });
                let slow = first.unwrap_or_default().chars().count();
                assert_eq!(
                    fast, slow,
                    "{label}：第 {i} 行（原始行 {raw:?}）快速口径 {fast} != 参照 {slow}"
                );
            }
            // 越界恒 0；⚠️ `line_str` 越界不是空串而是 panic（两个访问器口径不同，
            // 见 out_of_range_line_str_panics_while_len_chars_gives_zero）
            assert_eq!(
                doc.line_body_len_chars(doc.line_count() + 7),
                0,
                "{label}：越界行号须给 0"
            );
        }
    }

    /// 台账池 ⑪：`line_body_len_chars` 的注释曾写「与 `line_str` 的空串口径一致」，
    /// 实测 ropey 1.6.1 的 `Rope::line` 越界**直接 panic**——那句是假的（"越界给空串"是
    /// app 侧夹紧过的 `EditorCore::line_text` 的行为）。这条用例钉的是**机制本身**，
    /// 防下一轮照着错注释去"统一"两个访问器（那样做会把越界从崩溃变成静默空行）。
    #[test]
    fn out_of_range_line_str_panics_while_len_chars_gives_zero() {
        use std::panic::AssertUnwindSafe;
        let doc = Document::from_str("a\nb");
        let oob = doc.line_count() + 7;
        assert_eq!(doc.line_body_len_chars(oob), 0, "快算那侧自己限界");
        assert!(
            std::panic::catch_unwind(AssertUnwindSafe(|| doc.line_str(oob))).is_err(),
            "core 的 line_str 越界必须是 panic，不是空串"
        );
        // 界内那格不许被这条用例带偏
        assert_eq!(doc.line_str(1), "b");
        assert_eq!(doc.line_body_len_chars(1), 1);
    }

    #[test]
    fn trim_line_breaks_strips_one_break_unit_of_the_full_set() {
        // 「剥掉行尾单元」全仓只剩这一份实现（第 242 轮把四份抄写收到这里）。
        // 判据是「剥**一个**单元」而不是「反复剥掉所有 \n/\r」：异体行界必须认，
        // 而多字节行界（NEL 2 字节／LS·PS 3 字节）不能按字节宽度剥。
        let cases = [
            ("a\r\n", "a", "CRLF 是一个单元"),
            ("a\n", "a", "LF"),
            ("a\r", "a", "孤立 CR"),
            ("a\u{000B}", "a", "VT"),
            ("a\u{000C}", "a", "FF"),
            ("a\u{0085}", "a", "NEL：2 字节 1 字符"),
            ("a\u{2028}", "a", "LS：3 字节 1 字符"),
            ("a\u{2029}", "a", "PS：3 字节 1 字符"),
            ("a", "a", "末行无换行"),
            ("", "", "空串"),
            ("\n", "", "整行只有一个 LF"),
            ("\r\n", "", "整行只有一个 CRLF"),
            ("a\u{000C}\u{0085}", "a\u{000C}", "只剥末尾那一个单元"),
            ("中\u{2028}", "中", "宽字符 + LS"),
        ];
        for (input, want, label) in cases {
            assert_eq!(
                trim_line_breaks(input),
                want,
                "{label}：实得 {:?}",
                trim_line_breaks(input)
            );
        }

        // 两份实现同结论：`line_body_len_chars`（只看行末）与本函数（扫末尾字符），
        // 每格都用 rope 的一行原始串（含行尾）过一遍
        for (input, _, label) in cases {
            let doc = Document::from_str(input);
            let raw = doc.line_str(0);
            assert_eq!(
                doc.line_body_len_chars(0),
                trim_line_breaks(&raw).chars().count(),
                "{label}：第 0 行（{raw:?}）两份口径分叉"
            );
        }
    }

    #[test]
    fn normalize_never_rewrites_exotic_breaks() {
        // 定案 R-11「读按全集、写按三种」的**石头**：归一化只管 `\r\n`/`\n`/孤立 `\r`。
        // 异体行界字符是用户文件里的数据，哪天有人"顺手统一"把它们也改写，
        // 打开一份含 FF 的分页文本再保存就会静默变更正文——那格必须红在这里。
        let exotic = "a\u{000B}b\u{000C}c\u{0085}d\u{2028}e\u{2029}f";
        for target in [LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr] {
            assert_eq!(
                target.normalize(exotic),
                exotic,
                "{target:?} 归一化不该碰异体行界字符"
            );
        }
        // 同一条里带上 `\r\n`：证明归一化本身还活着（防整条短路成恒等蒙过上面四格）
        assert_eq!(LineEnding::Lf.normalize("x\r\ny\u{000C}"), "x\ny\u{000C}");
    }

    #[test]
    fn insert_and_remove_keep_line_index_consistent() {
        let mut doc = Document::from_str("hello\nworld\n");
        assert_eq!(doc.line_count(), 3);
        assert_eq!(doc.line_str(1), "world\n");

        // 在第一行中间插入带换行的文本
        doc.insert(5, ",\neditpad");
        assert_eq!(doc.line_count(), 4);
        assert_eq!(doc.line_str(0), "hello,\n");
        assert_eq!(doc.line_str(1), "editpad\n");

        doc.remove_range(0, 6);
        assert_eq!(doc.to_text(), "\neditpad\nworld\n");
        assert_eq!(doc.line_count(), 4);
    }

    #[test]
    fn empty_document_basics() {
        let mut doc = Document::new();
        assert!(doc.is_empty());
        assert_eq!(doc.text_len(), 0);
        assert_eq!(doc.line_count(), 1);

        doc.insert(0, "中文测试");
        assert_eq!(doc.text_len(), 4);
        assert_eq!(doc.line_str(0), "中文测试");
    }

    #[test]
    fn line_char_offset_conversion_roundtrip() {
        let doc = Document::from_str("ab\ncd中文\n");
        assert_eq!(doc.line_count(), 3);

        assert_eq!(doc.line_to_char(0), 0);
        assert_eq!(doc.line_to_char(1), 3);
        // "ab\n"(3) + "cd中文"(4) = 7，第 2 行（末尾空行）从偏移 8 开始
        assert_eq!(doc.line_to_char(2), 8);

        assert_eq!(doc.char_to_line(0), 0);
        assert_eq!(doc.char_to_line(2), 0); // 换行符属于所在行的末尾
        assert_eq!(doc.char_to_line(3), 1);
        assert_eq!(doc.char_to_line(7), 1); // 第 1 行的换行符
        assert_eq!(doc.char_to_line(8), 2); // 文档长度处 = 末尾空行

        // 行长含换行符
        assert_eq!(doc.line_len_chars(0), 3);
        assert_eq!(doc.line_len_chars(2), 0);
    }

    #[test]
    fn clone_is_independent_snapshot() {
        let doc = Document::from_str("abc");
        let snapshot = doc.clone();
        // 将来撤销栈就靠这种廉价快照实现
        let _ = snapshot;
    }

    // ---------- P38 内容相等比较 ----------

    #[test]
    fn content_eq_compares_text_and_eol_metadata() {
        // 同源克隆：内容与行尾元数据全同
        let doc = Document::from_str("hello\r\nworld");
        assert!(doc.content_eq(&doc.clone()));

        // 长度不同的快速短路
        assert!(!doc.content_eq(&Document::from_str("hello\r\nworl")));
        // 等长但内容不同（块级逐字节比对路径）
        assert!(!doc.content_eq(&Document::from_str("hello\r\nworlD")));

        // 同文不同主导行尾元数据：不算同一状态
        assert!(!Document::from_str("a\nb").content_eq(&Document::from_str("a\r\nb")));

        // 跨块构建（流式加载的 from_parts 路径）与一次性构建结果一致：
        // 块边界不同也不影响比较正确性
        let mut builder = ropey::RopeBuilder::new();
        builder.append("分块");
        builder.append("构建的长文本");
        let streamed = Document::from_parts(builder.finish(), LineEnding::Lf);
        assert!(streamed.content_eq(&Document::from_str("分块构建的长文本")));
    }

    // ---------- P9 主导行尾 ----------
    #[test]
    fn line_ending_detection_picks_dominant_style() {
        use LineEnding::{Cr, CrLf, Lf};
        // 空文本 / 无换行文本 → 保守默认 LF
        assert_eq!(LineEnding::detect(""), Lf);
        assert_eq!(LineEnding::detect("no newline at all"), Lf);

        assert_eq!(LineEnding::detect("a\nb\nc"), Lf);
        assert_eq!(LineEnding::detect("a\r\nb\r\nc"), CrLf);
        assert_eq!(LineEnding::detect("a\rb\rc"), Cr);

        // 混合行尾：多者胜
        assert_eq!(
            LineEnding::detect("a\r\nb\r\nc\nd"),
            CrLf,
            "CRLF 多于 LF 应判 CRLF"
        );
        assert_eq!(
            LineEnding::detect("a\nb\nc\r\nd"),
            Lf,
            "LF 多于 CRLF 应判 LF"
        );

        // 三者平票 → 回退 LF
        assert_eq!(LineEnding::detect("a\r\nb\nc\rd"), Lf);
    }

    #[test]
    fn normalize_rewrites_every_eol_to_target() {
        let mixed = "a\r\nb\nc\rd";
        assert_eq!(LineEnding::Lf.normalize(mixed), "a\nb\nc\nd");
        assert_eq!(LineEnding::CrLf.normalize(mixed), "a\r\nb\r\nc\r\nd");
        assert_eq!(LineEnding::Cr.normalize(mixed), "a\rb\rc\rd");

        // \r\n 必须整体消费：不得膨胀成两个换行
        assert_eq!(LineEnding::Lf.normalize("x\r\ny"), "x\ny");
        assert_eq!(LineEnding::CrLf.normalize("x\ny"), "x\r\ny");

        // 无换行内容（含 4 字节 emoji）原样保留
        assert_eq!(LineEnding::CrLf.normalize("中文🚀"), "中文🚀");
        assert_eq!(LineEnding::Lf.normalize(""), "");
    }

    #[test]
    fn from_str_detects_and_preserves_crlf_content() {
        let doc = Document::from_str("first\r\nsecond\r\n");
        assert_eq!(doc.line_ending(), LineEnding::CrLf);
        // 内容字节原样保留——保存路径往返一致，不悄悄改写用户的行尾
        assert_eq!(doc.to_text(), "first\r\nsecond\r\n");

        assert_eq!(Document::from_str("a\nb\n").line_ending(), LineEnding::Lf);
        assert_eq!(
            Document::new().line_ending(),
            LineEnding::Lf,
            "空文档默认 LF"
        );

        // 克隆快照（撤销栈的基础）必须带着同一行尾元数据
        let snapshot = doc.clone();
        assert_eq!(snapshot.line_ending(), LineEnding::CrLf);
    }

    // ---------- P322 粘贴缩进对齐 ----------

    /// 平移量的两格（补／剥）＋"剥不满"那一格：规则只认前缀关系。
    #[test]
    fn align_paste_indent_shifts_the_block_by_the_prefix_difference() {
        // 目标更深：块基准缩进为空，目标 4 空格 ⇒ 每条非空行补 4 空格
        assert_eq!(
            align_paste_indent("aaa\nbbb\n", "    "),
            "    aaa\n    bbb\n"
        );
        // 目标更浅：块基准 4 空格、目标 2 ⇒ 每条剥 2 个前导空白
        assert_eq!(
            align_paste_indent("    aaa\n    bbb\nccc\n", "  "),
            "  aaa\n  bbb\nccc\n",
            "比基准还浅的行不该被倒剥——有多少空白剥多少"
        );
        // 制表符同族：源 \t、目标 \t\t ⇒ 补一个 \t
        assert_eq!(align_paste_indent("\tx\n\ty\n", "\t\t"), "\t\tx\n\t\ty\n");
        // 剥不满：行首只有 2 个空白却要剥 4 ⇒ 只剥到第一个非空白字符为止
        assert_eq!(
            align_paste_indent("      deep\n  shallow\n", ""),
            "deep\nshallow\n",
            "绝不越过内容去截（这一格把「剥」的第二头钉住）"
        );
    }

    /// 三条刻意边界：单行不动、空行不补、行尾逐字节留在原处。
    #[test]
    fn align_paste_indent_leaves_single_line_blank_lines_and_endings_alone() {
        assert_eq!(
            align_paste_indent("solo", "    "),
            "solo",
            "单行没有相对结构可对"
        );
        assert_eq!(
            align_paste_indent("solo\n", "    "),
            "solo\n",
            "一行加尾换行仍是一块（切分器不许多切出幻影行）"
        );
        let blank = align_paste_indent("a\n\n    \nb\n", "  ");
        assert_eq!(
            blank, "  a\n\n    \n  b\n",
            "空行与纯空白行一律不补——否则粘完满片行尾空白"
        );
        // CRLF：行尾留在原处，只动行首空白
        assert_eq!(
            align_paste_indent("aaa\r\nbbb\r\n", "  "),
            "  aaa\r\n  bbb\r\n"
        );
        // 混用行尾（LF + CR + CRLF）各自保留
        assert_eq!(
            align_paste_indent("a\nb\rc\r\n", " ->"),
            " ->a\n ->b\r ->c\r\n",
            "行尾混用的粘贴块只该被改了缩进，不该被统一行尾"
        );
        // 基准取第一条**非空**行（块首是空行时往后找），而那个空行本身照旧不动
        assert_eq!(
            align_paste_indent("\n  a\n  b\n", ""),
            "\na\nb\n",
            "基准该是「  」而不是第一行那个空行——第一版期望把空行本身丢了"
        );
    }

    /// 定案 R-11「读按全集」：编辑器的行模型把 VT/FF/NEL/LS/PS 都当行界，而两份切行器
    /// 原先只认三种 ⇒ 一整块用异体行界分行的文本被当成"一行"，对齐整块不生效。
    /// ⚠️ 只许改**切分**，不许改内容：异体行界必须原样回吐（写侧仍只认三种）。
    #[test]
    fn align_paste_indent_reads_every_alternative_line_break_kind() {
        for brk in ['\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}'] {
            let src = format!("aaa{brk}bbb\n");
            assert_eq!(
                Document::from_str(&src).line_count(),
                3,
                "夹具自证：编辑器把 {brk:?} 当行界（正文两行＋幻影末行）"
            );
            assert_eq!(
                align_paste_indent(&src, "  "),
                format!("  aaa{brk}  bbb\n"),
                "{brk:?} 分出来的每一行都该补上目标缩进"
            );
        }
    }

    /// 互不为前缀（块用制表符、目标行用空格）⇒ 一个字节都不改。
    #[test]
    fn align_paste_indent_refuses_ambiguous_indent_pairs() {
        let src = "\tx\n\ty\n";
        assert_eq!(align_paste_indent(src, "  "), src, "混合风格必须原样");
        assert_eq!(align_paste_indent("  x\n  y\n", "\t"), "  x\n  y\n");
        // 缩进本来就相同 ⇒ 差值 0，也原样（不该多一次重建）
        assert_eq!(align_paste_indent("  x\n  y\n", "  "), "  x\n  y\n");
    }

    /// 切分器地基：行尾留在段里、空文档不产生幻影一行。
    #[test]
    fn split_lines_keep_ending_keeps_terminators_and_never_invents_one() {
        assert!(split_lines_keep_ending("").is_empty());
        assert_eq!(
            split_lines_keep_ending("no terminator"),
            vec!["no terminator"]
        );
        assert_eq!(
            split_lines_keep_ending("a\nb\rc\r\nd"),
            vec!["a\n", "b\r", "c\r\n", "d"]
        );
        assert_eq!(split_lines_keep_ending("a\n"), vec!["a\n"]);
    }
}
