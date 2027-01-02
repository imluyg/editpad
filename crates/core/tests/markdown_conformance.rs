//! Markdown 预览的规范语义一致性。
//!
//! 语料由 tools/markdown-conformance/generate.mjs 从固定版本的
//! CommonMark/GFM 规范样例离线生成。测试只调用公开的 parse_markdown，
//! 把结果与参考 AST 投影到同一套“预览语义”后比较；不比较 HTML 字符串。

use editpad_core::markdown::{parse_markdown, MdAlign, MdBlock, MdSpan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Span {
    text: String,
    styles: Vec<String>,
    link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Heading {
        level: usize,
        spans: Vec<Span>,
    },
    Paragraph {
        spans: Vec<Span>,
    },
    #[serde(rename = "code_block")]
    Code {
        lang: Option<String>,
        lines: Vec<String>,
    },
    ListItem {
        order: Option<usize>,
        indent: usize,
        task: Option<bool>,
        spans: Vec<Span>,
    },
    Quote {
        depth: usize,
        blocks: Vec<Block>,
    },
    Table {
        align: Vec<String>,
        header: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Rule,
}

#[derive(Debug, Deserialize)]
struct Case {
    number: u64,
    section: String,
    markdown: String,
    #[serde(default)]
    expected: Option<Vec<Block>>,
    #[serde(default)]
    deviation: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    counts: Counts,
}

#[derive(Debug, Deserialize)]
struct Counts {
    total: usize,
    expected: usize,
    deviations: usize,
}

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/markdown")
}

/// 只比较预览实际呈现的语义；样式按位归一，空段丢弃，相邻同样式段合并。
fn project_spans(spans: &[MdSpan]) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        let mut styles = Vec::new();
        if span.is_bold() {
            styles.push("bold".to_owned());
        }
        if span.is_italic() {
            styles.push("italic".to_owned());
        }
        if span.is_code() {
            styles.push("code".to_owned());
        }
        if span.is_strike() {
            styles.push("strike".to_owned());
        }
        if span.is_link() {
            styles.push("link".to_owned());
        }
        if span.is_image() {
            styles.push("image".to_owned());
        }
        let item = Span {
            text: span.text.clone(),
            styles,
            // 空目标在预览模型里没有可点击地址；参考投影也把它记成 None。
            link: span.link.clone().filter(|dest| !dest.is_empty()),
        };
        if let Some(prev) = out.last_mut() {
            if prev.styles == item.styles && prev.link == item.link {
                prev.text.push_str(&item.text);
                continue;
            }
        }
        out.push(item);
    }
    out
}

fn align_name(align: MdAlign) -> &'static str {
    match align {
        MdAlign::Left => "left",
        MdAlign::Center => "center",
        MdAlign::Right => "right",
    }
}

fn project(blocks: &[MdBlock]) -> Vec<Block> {
    blocks
        .iter()
        .map(|block| match block {
            MdBlock::Heading { level, spans } => Block::Heading {
                level: *level,
                spans: project_spans(spans),
            },
            MdBlock::Paragraph { spans } => Block::Paragraph {
                spans: project_spans(spans),
            },
            MdBlock::CodeBlock { lang, lines } => Block::Code {
                lang: lang.clone(),
                lines: lines.clone(),
            },
            MdBlock::ListItem {
                order,
                indent,
                task,
                spans,
                ..
            } => Block::ListItem {
                order: *order,
                indent: *indent,
                task: *task,
                spans: project_spans(spans),
            },
            MdBlock::Quote { depth, blocks } => Block::Quote {
                depth: *depth,
                blocks: project(blocks),
            },
            MdBlock::Table {
                align,
                header,
                rows,
            } => Block::Table {
                align: align
                    .iter()
                    .copied()
                    .map(align_name)
                    .map(str::to_owned)
                    .collect(),
                header: header.iter().map(|c| project_spans(c)).collect(),
                rows: rows
                    .iter()
                    .map(|row| row.iter().map(|c| project_spans(c)).collect())
                    .collect(),
            },
            MdBlock::Rule => Block::Rule,
            MdBlock::Footnotes { .. } => panic!("外部规范语料不应出现脚注块"),
        })
        .collect()
}

fn known_failures() -> BTreeMap<String, String> {
    let path = fixture_root().join("known-failures.json");
    let text = fs::read_to_string(&path).expect("read known-failures.json");
    serde_json::from_str(&text).expect("parse known-failures.json")
}

#[test]
fn markdown_preview_matches_projected_spec_semantics() {
    let root = fixture_root();
    let manifest: Manifest =
        serde_json::from_str(&fs::read_to_string(root.join("manifest.json")).unwrap()).unwrap();
    let known = known_failures();
    let mut total = 0usize;
    let mut deviations = 0usize;
    let mut expected_count = 0usize;
    let mut passed = 0usize;
    let mut failures: Vec<String> = Vec::new();
    let mut seen: BTreeMap<String, bool> = BTreeMap::new();
    let mut sections: BTreeMap<String, (usize, usize)> = BTreeMap::new();

    for source in ["commonmark", "gfm"] {
        let dir = root.join(source);
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for file in files {
            let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
            let cases: Vec<Case> =
                serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
            for case in cases {
                total += 1;
                let id = format!("{source}/{stem}#{}", case.number);
                if seen.insert(id.clone(), false).is_some() {
                    failures.push(format!("{id}: 样例编号重复"));
                    continue;
                }
                match (&case.expected, &case.deviation) {
                    (Some(_), Some(_)) => {
                        failures.push(format!("{id}: 同时写了 expected 与 deviation"));
                        continue;
                    }
                    (None, None) => {
                        failures.push(format!("{id}: 既没有 expected 也没有 deviation"));
                        continue;
                    }
                    (None, Some(reason)) => {
                        if reason.trim().is_empty() {
                            failures.push(format!("{id}: deviation 没有说明理由"));
                        }
                        deviations += 1;
                        continue;
                    }
                    (Some(_), None) => {}
                }
                expected_count += 1;
                let actual = project(&parse_markdown(&case.markdown));
                let expected = case.expected.as_ref().unwrap();
                let entry = sections.entry(format!("{source}/{stem}")).or_default();
                entry.0 += 1;
                if &actual == expected {
                    passed += 1;
                } else if known.contains_key(&id) {
                    entry.1 += 1;
                } else {
                    failures.push(format!(
                        "未登记的规范差异 {id} [{}] 输入={:?}\n  期望={}\n  实际={}",
                        case.section,
                        case.markdown,
                        serde_json::to_string(expected).unwrap(),
                        serde_json::to_string(&actual).unwrap()
                    ));
                }
            }
        }
    }

    for (id, reason) in &known {
        if !seen.contains_key(id) {
            failures.push(format!("{id}: known_failures 引用了不存在的语料"));
        }
        if reason.trim().is_empty() {
            failures.push(format!("{id}: known_failures 没有说明理由"));
        }
    }
    // 已修好的登记必须移除，避免“修好仍记债”的陈旧清单。
    for id in known.keys() {
        let source_and_rest = id.split_once('/').expect("known id 形状");
        let (rest, num) = source_and_rest.1.split_once('#').expect("known id 编号");
        let cases: Vec<Case> = serde_json::from_str(
            &fs::read_to_string(root.join(source_and_rest.0).join(format!("{rest}.json"))).unwrap(),
        )
        .unwrap();
        let Some(case) = cases.into_iter().find(|c| c.number.to_string() == num) else {
            continue;
        };
        if let Some(expected) = &case.expected {
            if &project(&parse_markdown(&case.markdown)) == expected {
                failures.push(format!("{id}: 已通过，应从 known_failures 移除"));
            }
        }
    }

    assert_eq!(total, manifest.counts.total, "语料总数与 manifest 不一致");
    assert_eq!(
        expected_count, manifest.counts.expected,
        "expected 数与 manifest 不一致"
    );
    assert_eq!(
        deviations, manifest.counts.deviations,
        "deviation 数与 manifest 不一致"
    );

    eprintln!(
        "Markdown 规范语义：总计 {total}，语义通过 {passed}，已登记待修 {}，显式偏差 {deviations}",
        known.len()
    );
    for (name, (all, known_failed)) in &sections {
        eprintln!("  {name}: {all} 条，待修 {known_failed}");
    }
    assert!(
        failures.is_empty(),
        "Markdown 规范语义差异 {} 条：\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
