//! 中文排版工具（P399）：中英文之间加空格、半角标点转全角。
//!
//! 两件都是"中文写作者日常手痒"的动作，但都可能改坏代码 —— 所以只做显式命令
//! （有选区只作用选区），绝不挂在打字路径上，且一律可一步撤销。
//!
//! 口径：
//! - **加空格**：只在 CJK 宽字符（汉字/假名/谚文）与 ASCII 字母数字**直接相邻**
//!   时插入一个半角空格；已经隔了空格/换行/标点的位置一律不动（所以是幂等的）。
//!   全角字母数字不参与——它们本身已是宽字形，再加空格只会把版面撑散。
//! - **标点转全角**：只有逗号、句号、问号、叹号、冒号、分号六个半角标点，
//!   且**左侧紧邻（跳过空白）的那个字符是 CJK** 时才转。数字里的 "1,000"、
//!   路径里的 "file.txt"、代码里的 "a,b" 左侧都是 ASCII ⇒ 原样不动。
//!   括号/引号刻意不转：代码与 Markdown 里它们太常见，收益远不值那个风险。

use crate::stats::is_han;

/// 这个字符是否属于"需要和 ASCII 词隔开"的 CJK 宽字符。
///
/// 汉字走 stats 那一份（唯一来源），另补假名与谚文——中日韩混排的文本里
/// 它们和英文相邻时的排版诉求与汉字完全相同。
pub fn is_cjk_wide(c: char) -> bool {
    is_han(c)
        || matches!(
            c as u32,
            0x3040..=0x30FF       // 平假名 + 片假名
                | 0x31F0..=0x31FF // 片假名语音扩展
                | 0xAC00..=0xD7AF // 谚文音节
                | 0x1100..=0x11FF // 谚文字母
                | 0x3130..=0x318F // 谚文兼容字母
        )
}

/// 两个相邻字符之间是否需要插一个空格。
fn needs_gap(a: char, b: char) -> bool {
    (is_cjk_wide(a) && b.is_ascii_alphanumeric()) || (a.is_ascii_alphanumeric() && is_cjk_wide(b))
}

/// 在 CJK 宽字符与 ASCII 字母数字之间补一个半角空格。
///
/// 幂等：已经隔开的地方两侧都不是"直接相邻"，再跑一遍不会多出空格。
pub fn space_cjk_latin(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + src.len() / 8 + 4);
    let mut prev: Option<char> = None;
    for c in src.chars() {
        if prev.is_some_and(|p| needs_gap(p, c)) {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// 半角标点转全角的映射（只这六个）。
fn fullwidth_punct(c: char) -> Option<char> {
    match c {
        ',' => Some('，'),
        '.' => Some('。'),
        '?' => Some('？'),
        '!' => Some('！'),
        ':' => Some('：'),
        ';' => Some('；'),
        _ => None,
    }
}

/// 把"左侧紧邻中文"的半角标点换成全角。
///
/// 判据只看**同一行内**左侧（跳过空格与制表符）：中文句子里的标点总是跟在
/// 中文后面；而 "1,000"、"file.txt"、"a,b" 的左侧都是 ASCII，天然被排除。
/// 刻意不看右侧——右侧是英文时（"中文,English"）恰恰是用户最想转的那一格。
/// 行界重置判据：换行后行首的半角标点不转（繁体/代码排版里，行首逗号多半
/// 不属于上一句）。
pub fn normalize_cjk_punctuation(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    // 同一行内上一个已输出的非空白字符。
    let mut last_non_space: Option<char> = None;
    for c in src.chars() {
        let on_cjk = last_non_space.is_some_and(is_cjk_wide);
        let converted = fullwidth_punct(c).filter(|_| on_cjk).unwrap_or(c);
        out.push(converted);
        if crate::search::is_line_break(c) {
            last_non_space = None;
        } else if !c.is_whitespace() {
            last_non_space = Some(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_are_inserted_between_han_and_ascii_words() {
        assert_eq!(space_cjk_latin("中文English混排"), "中文 English 混排");
        assert_eq!(space_cjk_latin("第1章"), "第 1 章");
        assert_eq!(space_cjk_latin("Rust很好用"), "Rust 很好用");
        // 已经隔开的位置不再动（幂等）
        let once = space_cjk_latin("中文 English 混排");
        assert_eq!(once, "中文 English 混排");
        assert_eq!(space_cjk_latin(&once), once);
    }

    #[test]
    fn spaces_are_not_added_across_punctuation_or_line_breaks() {
        assert_eq!(space_cjk_latin("中文,English"), "中文,English");
        assert_eq!(space_cjk_latin("中文。English"), "中文。English");
        assert_eq!(space_cjk_latin("中文\nEnglish"), "中文\nEnglish");
        assert_eq!(space_cjk_latin("中文-English"), "中文-English");
        // 全角字母数字是宽字形，不补空格
        assert_eq!(space_cjk_latin("中文ＡＢＣ"), "中文ＡＢＣ");
        // ASCII 标点与数字的两侧都不越界
        assert_eq!(space_cjk_latin("a1 b2"), "a1 b2");
    }

    #[test]
    fn kana_and_hangul_behave_like_han() {
        assert_eq!(space_cjk_latin("かなEnglish"), "かな English");
        assert_eq!(space_cjk_latin("한글English"), "한글 English");
    }

    #[test]
    fn punctuation_is_converted_only_after_cjk() {
        assert_eq!(
            normalize_cjk_punctuation("今天天气不错,我们去公园吧."),
            "今天天气不错，我们去公园吧。"
        );
        assert_eq!(
            normalize_cjk_punctuation("真的吗?太好了!注意: 别碰; 这里"),
            "真的吗？太好了！注意： 别碰； 这里"
        );
        // 右侧是英文也照转（左侧中文才是判据）
        assert_eq!(normalize_cjk_punctuation("中文,English"), "中文，English");
        // 左侧是 ASCII ⇒ 原样
        assert_eq!(normalize_cjk_punctuation("a,b"), "a,b");
        assert_eq!(normalize_cjk_punctuation("1,000.5"), "1,000.5");
        assert_eq!(normalize_cjk_punctuation("file.txt"), "file.txt");
        // 行首/空白后的标点不动（换行重置判据：上一行是中文也不转）
        assert_eq!(normalize_cjk_punctuation(",abc"), ",abc");
        assert_eq!(normalize_cjk_punctuation("中文\n,abc"), "中文\n,abc");
        // 幂等
        let once = normalize_cjk_punctuation("中文, 很好.");
        assert_eq!(once, "中文， 很好。");
        assert_eq!(normalize_cjk_punctuation(&once), once);
    }

    #[test]
    fn punctuation_ignores_ascii_parentheses_and_quotes() {
        // 括号与引号刻意不转
        assert_eq!(
            normalize_cjk_punctuation("他说\"好\",然后(走了)"),
            "他说\"好\",然后(走了)"
        );
    }

    #[test]
    fn full_document_pass_is_composable_and_line_scoped() {
        let text = "第一段: Hello世界!\r\n第二段,再见.";
        assert_eq!(
            space_cjk_latin(&normalize_cjk_punctuation(text)),
            "第一段： Hello 世界！\r\n第二段，再见。"
        );
    }
}
