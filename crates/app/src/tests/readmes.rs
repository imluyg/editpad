//! README 与文档入口的结构对账。
//!
//! 中文 `README.md` 是仓库首页和权威入口，`README.en.md` 是发版时同步的英文摘要。
//! 完整功能表在 `docs/manual.md`，两份首页只保留定位、上手、边界和文档索引。
//! 这里钉三件事：两条首页结构齐步、权威声明仍在、首页不退回成完整手册且链接目标存在。
//!
//! 背景：英文 README 曾承诺过代码做不到的能力，所以两边必须互相校验；中文首页曾把
//! 几十项功能全铺在一页里，新读者找不到入口，因此完整清单迁入手册。

/// 读仓库根下的文件（`CARGO_MANIFEST_DIR` 是 `crates/app`）。
fn repo_file(relative: &str) -> String {
    let full = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    std::fs::read_to_string(&full)
        .unwrap_or_else(|e| panic!("读 {} 失败：{e}（用例跑在仓库根之外？）", full.display()))
}

fn count_prefixes(text: &str, prefix: &str) -> usize {
    text.lines().filter(|l| l.starts_with(prefix)).count()
}

/// 取文件里**第一个**引用块（`>` 开头的连续几行）拼成一段——口径公告就钉在
/// 首屏那块，不是“全文某处出现过这个词”。
fn first_blockquote(text: &str) -> String {
    let mut out = String::new();
    let mut started = false;
    for line in text.lines() {
        match line.strip_prefix('>') {
            Some(rest) => {
                started = true;
                out.push_str(rest.trim());
                out.push(' ');
            }
            None if started => break,
            None => {}
        }
    }
    out
}

const README_SECTIONS_MIN: usize = 4;
const README_BULLETS_MIN: usize = 5;
const README_MAX_LINES: usize = 180;

#[test]
fn both_readmes_declare_which_one_is_authoritative() {
    let zh = repo_file("README.md");
    let en = repo_file("README.en.md");
    let en_note = first_blockquote(&en);
    // 中文首页就是权威入口，文末声明“谁为准＋另一份是谁”。
    assert!(
        zh.lines()
            .any(|l| l.contains("以本文为准") && l.contains("README.en.md")),
        "中文 README 要有一句声明口径（谁为准＋另一份是谁）"
    );
    assert!(
        en_note.to_lowercase().contains("authoritative") && en_note.contains("](README.md)"),
        "英文 README 的首屏公告要把权威指回中文首页那份"
    );
    assert!(
        !zh.contains("README.zh.md") && !en.contains("README.zh.md"),
        "两份 README 里还留着改走前的老文件名，那是死链"
    );
}

/// 结构齐步：小节数与功能入口数一致；首页长度有上限，完整清单由手册承载。
#[test]
fn the_two_readmes_stay_structurally_in_step() {
    let zh = repo_file("README.md");
    let en = repo_file("README.en.md");
    assert_eq!(
        count_prefixes(&en, "## "),
        count_prefixes(&zh, "## "),
        "两份 README 的小节数分叉了"
    );
    assert_eq!(
        count_prefixes(&en, "- **"),
        count_prefixes(&zh, "- **"),
        "两份 README 的功能入口数分叉了"
    );
    // 反空转自证：首页仍须有实质内容，但不能退回成把全部功能摊开的手册。
    assert!(
        count_prefixes(&zh, "## ") >= README_SECTIONS_MIN
            && count_prefixes(&en, "## ") >= README_SECTIONS_MIN,
        "README 小节少得可疑：读到的是不是同一份文件？"
    );
    assert!(
        count_prefixes(&zh, "- **") >= README_BULLETS_MIN
            && count_prefixes(&en, "- **") >= README_BULLETS_MIN,
        "README 要点少得可疑"
    );
    assert!(
        zh.lines().count() <= README_MAX_LINES && en.lines().count() <= README_MAX_LINES,
        "README 又回到了长功能清单：完整参考应放进 docs/manual.md，首页只留入口"
    );
    // 中英文首页都要把读者送到同一组共同文档；只看其中一份会漏掉另一份的漂移。
    for target in [
        "(docs/manual.md)",
        "(CHANGELOG.md)",
        "(docs/architecture.md)",
        "(docs/accessibility.md)",
        "(docs/release-checklist.md)",
        "(CONTRIBUTING.md)",
    ] {
        assert!(zh.contains(target), "中文 README 缺少文档入口 {target}");
        assert!(en.contains(target), "英文 README 缺少文档入口 {target}");
    }
}

/// 首页可以短，完整功能参考不能丢：手册与工程文档必须实际存在且不是空壳。
#[test]
fn the_manual_and_engineering_docs_carry_the_reference() {
    let manual = repo_file("docs/manual.md");
    assert!(manual.contains("# Editpad 功能手册"));
    assert!(manual.contains("[README](../README.md)"));
    assert!(
        count_prefixes(&manual, "## ") > 10 && count_prefixes(&manual, "- **") > 10,
        "功能手册应保留完整的章节与功能条目"
    );
    for rel in [
        "docs/architecture.md",
        "docs/decisions/README.md",
        "docs/decisions/0001-encoding.md",
        "docs/decisions/0002-snapshots-and-close.md",
        "docs/accessibility.md",
        "docs/release-checklist.md",
        "CHANGELOG.md",
    ] {
        let text = repo_file(rel);
        let meaningful = text.lines().filter(|l| !l.trim().is_empty()).count();
        assert!(meaningful > 5, "{rel} 只有开头几行，不能算完整文档");
    }
}
