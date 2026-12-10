//! 文档统计（P398）：行数 / 字符数 / 汉字 / 单词 / 段落。
//!
//! 主用例是中文长文与代码文件——用户想知道"这一篇多少字、多少段"，
//! 而状态栏只给长度与行数。全部纯函数、流式一遍过（按底层存储块喂进来，
//! 不物化整份正文），因此 50 MB 的日志也只多走一遍字符流。
//!
//! 口径（刻意写死在这里，改它等于改用户看到的读数）：
//! - **行数**按 ropey 的行界全集（crate::search::is_line_break），CRLF 计一个
//!   行界单元；空文档算 1 行，与 Document::line_count 同源；
//! - **字符数**计 Unicode scalar（含行界），与状态栏「长度」同单位；
//! - **字符数（不计空白）** = 非 char::is_whitespace 的字符；
//! - **汉字**只数 CJK 统一表意（含扩展 A~I 与兼容区），全角标点/假名/谚文不算——
//!   它们不该被说成"汉字"；
//! - **单词**是"非汉字的字母数字（含下划线）连续段"，汉字逐字另计；
//! - **段落**是"连续非空白行"的一段：空行与纯空白行都是分隔符，文档尾的
//!   收尾换行不额外算一段。

use crate::document::Document;
use crate::search::{is_line_break, is_word_char};

/// 一份文本的统计读数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextStats {
    /// 行数（空文档 = 1，与编辑器行模型一致）
    pub lines: usize,
    /// 非空行数（至少有一个非空白字符的行）
    pub non_blank_lines: usize,
    /// 字符数（Unicode scalar，含行界）
    pub chars: usize,
    /// 字符数（不计空白；行界本身也是空白，不算）
    pub chars_no_space: usize,
    /// 汉字个数
    pub han: usize,
    /// 单词个数（非汉字的字母数字连续段）
    pub words: usize,
    /// 段落数（连续非空白行的一段）
    pub paragraphs: usize,
}

/// 这个字符是否 CJK 统一表意文字（含扩展区与兼容区）。
///
/// 只认"汉字"本身：全角标点（U+FF01..）、假名（U+3040..）、谚文（U+AC00..）
/// 都不在内——统计面板把它们叫"汉字"就是错话。
pub fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF          // 基本区
            | 0x3400..=0x4DBF    // 扩展 A
            | 0xF900..=0xFAFF    // 兼容表意
            | 0x20000..=0x3134F  // 扩展 B~I ＋ 兼容补充（2F800..2FA1F）
    )
}

impl TextStats {
    /// 统计一段文本。
    pub fn of_str(text: &str) -> TextStats {
        let mut counter = Counter::new();
        counter.push_str(text);
        counter.finish()
    }

    /// 按存储块流式统计（块边界可以切开任何字符序列之外——str 的块
    /// 天然停在 UTF-8 边界上，跨块的 CRLF 由计数器自己配对）。
    pub fn of_chunks<'a>(chunks: impl IntoIterator<Item = &'a str>) -> TextStats {
        let mut counter = Counter::new();
        for chunk in chunks {
            counter.push_str(chunk);
        }
        counter.finish()
    }

    /// 统计整份文档（零拷贝遍历底层存储块）。
    pub fn of_document(doc: &Document) -> TextStats {
        Self::of_chunks(doc.chunks())
    }

    /// 统计文档的字符区间 [start, end)（选区统计用）。
    ///
    /// 越界与倒序一律夹紧：start > end 时退化成空区间（读数为空文档口径），
    /// 免得调用方各写一份钳制后两边读数不一致。
    pub fn of_document_range(doc: &Document, start: usize, end: usize) -> TextStats {
        let len = doc.text_len();
        let start = start.min(len);
        let end = end.min(len).max(start);
        Self::of_chunks(doc.chunks_in_chars(start, end))
    }
}

/// 逐块字符流的累加器（行界 / 单词 / 段落的跨块状态都在这里）。
struct Counter {
    stats: TextStats,
    /// 上一块以回车收尾：它是不是 CRLF 的前半，要等这一块的头一个字符裁决。
    pending_cr: bool,
    /// 正处在一个（非汉字）单词里。
    in_word: bool,
    /// 当前行已出现过非空白字符。
    line_has_text: bool,
    /// 当前这一段（连续非空白行）已经计过。
    in_paragraph: bool,
}

impl Counter {
    fn new() -> Counter {
        Counter {
            stats: TextStats {
                lines: 1,
                ..TextStats::default()
            },
            pending_cr: false,
            in_word: false,
            line_has_text: false,
            in_paragraph: false,
        }
    }

    fn end_line(&mut self) {
        self.in_word = false;
        if self.line_has_text {
            self.stats.non_blank_lines += 1;
            if !self.in_paragraph {
                self.stats.paragraphs += 1;
                self.in_paragraph = true;
            }
        } else {
            self.in_paragraph = false;
        }
        self.line_has_text = false;
    }

    fn push_str(&mut self, s: &str) {
        for c in s.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if c == '\n' {
                    // CRLF 是一个行界单元：行号已经由前面那个回车加过，这里只记账。
                    self.stats.chars += 1;
                    continue;
                }
            }
            self.stats.chars += 1;
            if c == '\r' {
                self.stats.lines += 1;
                self.end_line();
                self.pending_cr = true;
                continue;
            }
            if is_line_break(c) {
                self.stats.lines += 1;
                self.end_line();
                continue;
            }
            if !c.is_whitespace() {
                self.stats.chars_no_space += 1;
                self.line_has_text = true;
            }
            if is_han(c) {
                self.stats.han += 1;
                self.in_word = false;
            } else if is_word_char(c) {
                if !self.in_word {
                    self.stats.words += 1;
                    self.in_word = true;
                }
            } else {
                self.in_word = false;
            }
        }
    }

    fn finish(mut self) -> TextStats {
        // 收尾：最后一行没有行界，仍要给它结段。
        self.end_line();
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(text: &str) -> TextStats {
        TextStats::of_str(text)
    }

    #[test]
    fn empty_text_is_one_empty_line() {
        let s = stats("");
        assert_eq!(s.lines, 1, "空文档按行模型算 1 行");
        assert_eq!(s.non_blank_lines, 0);
        assert_eq!(s.chars, 0);
        assert_eq!(s.chars_no_space, 0);
        assert_eq!(s.han, 0);
        assert_eq!(s.words, 0);
        assert_eq!(s.paragraphs, 0, "空文档没有段落");
    }

    #[test]
    fn latin_words_characters_and_paragraphs() {
        let s = stats("hello world\nsecond line\n");
        assert_eq!(
            s.lines, 3,
            "收尾换行后的空行也算一行（与 line_count 同口径）"
        );
        assert_eq!(s.non_blank_lines, 2);
        assert_eq!(s.chars, 24);
        assert_eq!(s.chars_no_space, 20);
        assert_eq!(s.words, 4);
        assert_eq!(s.paragraphs, 1, "相邻两行之间没有空行 ⇒ 同一段");
        assert_eq!(s.han, 0);
    }

    #[test]
    fn blank_lines_split_paragraphs_and_are_not_counted() {
        let s = stats("a\n\n\n   \n b \n");
        assert_eq!(s.lines, 6);
        assert_eq!(s.non_blank_lines, 2);
        assert_eq!(
            s.paragraphs, 2,
            "空行与纯空白行都是分隔符，且自身不成为段落"
        );
        assert_eq!(s.words, 2);
        assert_eq!(s.chars_no_space, 2);
    }

    #[test]
    fn han_counts_only_ideographs() {
        let s = stats("中文abc测试，。!");
        assert_eq!(s.han, 4, "逗号、句号、感叹号是标点，不算汉字");
        assert_eq!(s.chars, 10, "汉字 4 ＋ abc 3 ＋ 标点 3");
        assert_eq!(s.words, 1, "汉字逐字计，拉丁串 abc 计 1 个单词");
    }

    #[test]
    fn digits_and_latin_split_by_han_are_two_words() {
        let s = stats("第1章ABC版");
        assert_eq!(s.han, 3, "第、章、版 三个汉字；1 是数字");
        assert_eq!(s.words, 2, "'1' 与 'ABC' 是两段（被汉字隔开）");
    }

    #[test]
    fn crlf_counts_as_one_line_break_and_two_characters() {
        let s = stats("a\r\nb\r\n");
        assert_eq!(s.lines, 3, "CRLF 是一个行界单元");
        assert_eq!(
            s.chars, 6,
            "字符数仍按 Unicode scalar 计（回车与换行各一个）"
        );
        assert_eq!(s.non_blank_lines, 2);
        assert_eq!(s.paragraphs, 1);
        assert_eq!(s.words, 2);
    }

    #[test]
    fn exotic_line_breaks_follow_the_editor_line_model() {
        // VT / FF / NEL / LS / PS 都是 ropey 的行界（R-11 的读侧全集）。
        let s = stats("a\u{000B}b\u{2028}c");
        assert_eq!(s.lines, 3);
        assert_eq!(s.non_blank_lines, 3);
        assert_eq!(s.paragraphs, 1);
        assert_eq!(s.chars, 5);
    }

    #[test]
    fn chunk_boundaries_do_not_change_the_reading() {
        let text = "第一章\r\nHello, 世界！\r\n\r\n结尾\n";
        let whole = TextStats::of_str(text);
        let mut boundaries: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        boundaries.push(text.len());
        // 逐字符块：每一块都在 UTF-8 边界上，CRLF 会被切成两块。
        let chunks: Vec<&str> = boundaries.windows(2).map(|w| &text[w[0]..w[1]]).collect();
        assert_eq!(TextStats::of_chunks(chunks), whole);
        // 三字符一块：CRLF 落在同一块里也必须是同一个答案。
        let chars: Vec<char> = text.chars().collect();
        let mut acc = Counter::new();
        for w in chars.chunks(3) {
            let s: String = w.iter().collect();
            acc.push_str(&s);
        }
        assert_eq!(acc.finish(), whole, "跨块 CRLF 必须配成一个行界单元");
    }

    #[test]
    fn document_range_matches_slice_and_clamps() {
        let doc = Document::from_str("alpha\n中文 beta\n\ngamma");
        let full = TextStats::of_document(&doc);
        assert_eq!(
            full,
            TextStats::of_str(&doc.to_text()),
            "整份文档与整串同读数"
        );
        assert_eq!(full.lines, 4);
        // 选区 = 第二行 "中文 beta"（字符序号 6..13，不含行尾换行）
        let sel = TextStats::of_document_range(&doc, 6, 13);
        assert_eq!(sel, TextStats::of_str("中文 beta"));
        assert_eq!(sel.lines, 1);
        assert_eq!(sel.non_blank_lines, 1);
        assert_eq!(sel.han, 2);
        assert_eq!(sel.words, 1);
        assert_eq!(sel.paragraphs, 1);
        // 倒序退化成空区间，不 panic
        assert_eq!(
            TextStats::of_document_range(&doc, 9, 3),
            TextStats::of_str("")
        );
        // 越界夹紧到文末
        assert_eq!(
            TextStats::of_document_range(&doc, 0, usize::MAX),
            TextStats::of_document(&doc)
        );
    }
}
