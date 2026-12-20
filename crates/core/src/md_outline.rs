//! Markdown 顶层标题索引、slug 与页内锚点解析（纯逻辑）。
use crate::markdown::{MdBlock, MdSpan};
use std::collections::{HashMap, HashSet};

/// 一条顶层标题的大纲项。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MdHeading {
    /// 顶层块表里的下标。
    pub block: usize,
    pub level: usize,
    pub title: String,
    pub slug: String,
}

fn plain_title(spans: &[MdSpan]) -> String {
    let mut out = String::new();
    for span in spans {
        out.push_str(&span.text);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// GitHub 风格的简化 slug：转小写、空白折叠成 `-`、保留字母/数字/汉字及 `_`/`-`，
/// 其余标点符号去掉；空标题用 `section`。重复标题的去重由 [`heading_anchors`] 负责。
pub fn slugify(title: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_whitespace() {
            pending_dash = !out.is_empty();
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '-' {
            if pending_dash && !out.ends_with('-') && c != '-' {
                out.push('-');
            }
            pending_dash = false;
            out.push(c);
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "section".to_owned()
    } else {
        out
    }
}

/// 从顶层块表生成标题索引（引用里的标题不进大纲）；重复 slug 依次加 `-1`、`-2`。
pub fn heading_anchors(blocks: &[MdBlock]) -> Vec<MdHeading> {
    let mut used: HashSet<String> = HashSet::new();
    let mut next_suffix: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for (block, b) in blocks.iter().enumerate() {
        let MdBlock::Heading { level, spans } = b else {
            continue;
        };
        let title = plain_title(spans);
        let base = slugify(&title);
        let mut slug = base.clone();
        if used.contains(&slug) {
            let mut n = *next_suffix.get(&base).unwrap_or(&1);
            loop {
                let candidate = format!("{base}-{n}");
                n += 1;
                if !used.contains(&candidate) {
                    slug = candidate;
                    break;
                }
            }
            next_suffix.insert(base.clone(), n);
        } else {
            next_suffix.entry(base.clone()).or_insert(1);
        }
        used.insert(slug.clone());
        out.push(MdHeading {
            block,
            level: (*level).clamp(1, 6),
            title,
            slug,
        });
    }
    out
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 解码 URL 片段里的 `%XX`；遇到坏编码或非 UTF-8 时原样返回。
pub fn decode_fragment(fragment: &str) -> String {
    let bytes = fragment.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut changed = false;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(a * 16 + b);
                i += 3;
                changed = true;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    if !changed {
        return fragment.to_owned();
    }
    String::from_utf8(out).unwrap_or_else(|_| fragment.to_owned())
}

/// `#片段` 在给定标题集合里可解析成锚点时返回解码后的 slug。
pub fn anchor_for_dest(dest: &str, anchors: &HashSet<String>) -> Option<String> {
    let frag = dest.strip_prefix('#')?;
    if frag.is_empty() {
        return None;
    }
    let decoded = decode_fragment(frag);
    anchors.contains(&decoded).then_some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse_markdown;

    #[test]
    fn slug_keeps_cjk_and_dedupes() {
        let blocks =
            parse_markdown("# 入门 指南\n## **粗体** `code`\n# 入门 指南\n# 入门 指南\n# !!!\n");
        let h = heading_anchors(&blocks);
        assert_eq!(
            h.iter().map(|x| x.slug.as_str()).collect::<Vec<_>>(),
            vec![
                "入门-指南",
                "粗体-code",
                "入门-指南-1",
                "入门-指南-2",
                "section"
            ]
        );
        assert_eq!(h[0].title, "入门 指南");
        assert_eq!(h[1].title, "粗体 code");
    }

    #[test]
    fn fragment_decodes_utf8_and_bad_encoding_stays_literal() {
        assert_eq!(decode_fragment("%E5%85%A5%E9%97%A8"), "入门");
        assert_eq!(decode_fragment("%ZZ"), "%ZZ");
        let mut set = HashSet::new();
        set.insert("入门".to_owned());
        assert_eq!(
            anchor_for_dest("#%E5%85%A5%E9%97%A8", &set).as_deref(),
            Some("入门")
        );
        assert_eq!(anchor_for_dest("#不存在", &set), None);
        assert_eq!(anchor_for_dest("#", &set), None);
    }
}
