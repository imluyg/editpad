//! 健壮性边界输入批（P49，第 39 轮建议 1 落地 · core 层）。
//!
//! 钉住契约：空文档 / 单行无换行 / 超长行 / 4 字节 emoji / CRLF 混合 /
//! 非法 UTF-8 / 空文件 / 重复加载同一文件 / 保存往返 / 编码 × 行尾的字节级
//! 往返（UTF-8、UTF-8 BOM、GBK × LF/CRLF，外加 UTF-16LE/BE 带 BOM 写盘与
//! M1/E1 的九编码 × LF/CRLF 矩阵）
//! ——全程不 panic、度量（字符/字节/行数）一致、行尾与编码判定符合既有语义。
//! app 层的「超大行号跳转 / 重复打开 / 加载中关窗」见 main.rs 对应测试。

use editpad_core::{
    decode, find_all_document, load_document_streaming, replace_all_document,
    save_document_encoded, save_document_with_encoding, ByteOrder, CoreError, Document, LineEnding,
    SaveEncoding, TextEncoding,
};
use std::path::PathBuf;

/// 测试专用临时目录（进程级唯一子目录，测试尾部自行清理）。
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("editpad-boundary-{}-{}", std::process::id(), tag));
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

// ---------- 空文档 ----------

#[test]
fn empty_document_metrics_and_edits() {
    let doc = Document::from_str("");
    assert!(doc.is_empty());
    assert_eq!(doc.text_len(), 0);
    assert_eq!(doc.text_len_bytes(), 0);
    // ropey 语义：空文本也有 1 行（与多数编辑器一致，光标停在 0,0）
    assert_eq!(doc.line_count(), 1);
    assert_eq!(doc.line_str(0), "");
    assert_eq!(doc.line_ending(), LineEnding::Lf);

    // 空文档上插入 / 删空 / 查找 / 替换都不 panic 且结果正确
    let mut doc = doc;
    doc.insert(0, "first");
    assert_eq!(doc.to_text(), "first");
    doc.remove_range(0, 5);
    assert!(doc.is_empty());
    assert!(find_all_document(&doc, "x", true).is_empty());
    let (text, n) = replace_all_document(&doc, "x", "y", true);
    assert_eq!(n, 0);
    assert_eq!(text, "");
    assert!(doc.is_empty());

    // 两个空文档视为同一内容状态（P38 content_eq 契约）
    assert!(Document::from_str("").content_eq(&Document::from_str("")));
}

// ---------- 单行（无换行） ----------

#[test]
fn single_line_without_trailing_newline() {
    let mut doc = Document::from_str("hello");
    assert_eq!(doc.line_count(), 1);
    assert_eq!(doc.line_ending(), LineEnding::Lf, "无换行 → 默认 LF");
    assert_eq!(doc.line_str(0), "hello");
    assert_eq!(doc.line_to_char(0), 0);
    assert_eq!(doc.char_to_line(4), 0);

    // 追加换行 + 第二行：行数与定位跟随（eol 元数据保持建文档时的判定）
    doc.insert(5, "\nworld");
    assert_eq!(doc.line_count(), 2);
    assert_eq!(doc.line_to_char(1), 6);
    assert_eq!(doc.char_to_line(8), 1);
    assert_eq!(doc.line_ending(), LineEnding::Lf);
}

// ---------- 超长行 ----------

#[test]
fn very_long_line_operations_and_metrics() {
    // 20 万字符单行（P13 超宽行场景的最小核心等价物；ropey 操作 O(log n)）
    let long = format!("{}end", "x".repeat(200_000));
    let mut doc = Document::from_str(&long);
    assert_eq!(doc.line_count(), 1);
    assert_eq!(doc.text_len(), 200_003);
    assert_eq!(doc.line_to_char(0), 0);
    assert_eq!(doc.char_to_line(0), 0);
    assert_eq!(doc.char_to_line(199_999), 0);
    assert_eq!(doc.char_to_line(200_002), 0, "整行都在第 0 行");

    // 行中插入不改变行数；删除区间后长度守恒
    doc.insert(100_000, "!");
    assert_eq!(doc.line_count(), 1);
    assert_eq!(doc.text_len(), 200_004);
    doc.remove_range(100_000, 100_001);
    assert_eq!(doc.to_text(), long);

    // 超长行内查找：命中列号即字符列
    let hits = find_all_document(&doc, "end", true);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 0);
    assert_eq!(hits[0].col, 200_000);
    assert_eq!(hits[0].len_chars, 3);
}

// ---------- 4 字节 emoji ----------

#[test]
fn four_byte_emoji_char_byte_and_search_boundaries() {
    // 😀 = U+1F600，4 字节。字符/字节两套口径必须分开算对（P31 字节节流的根基）
    let text = "a\u{1F600}b\nc\u{1F600}";
    let doc = Document::from_str(text);
    assert_eq!(doc.text_len(), 6, "Unicode scalar 口径：emoji 记 1");
    assert_eq!(
        doc.text_len_bytes(),
        1 + 4 + 1 + 1 + 1 + 4,
        "UTF-8 字节口径"
    );
    assert_eq!(doc.line_count(), 2);
    assert_eq!(doc.line_str(0), "a\u{1F600}b\n");
    assert_eq!(doc.line_str(1), "c\u{1F600}");
    assert_eq!(doc.line_to_char(1), 4);
    assert_eq!(doc.char_to_line(5), 1, "第二个 emoji 在第 1 行");

    // 删除区间恰好覆盖一个 emoji（按字符下标，不产生半字符）
    let mut doc2 = Document::from_str(text);
    doc2.remove_range(1, 3); // 删 "😀b"
    assert_eq!(doc2.to_text(), "a\nc\u{1F600}");

    // emoji 作为查询串：命中列号按字符计
    let hits = find_all_document(&doc, "\u{1F600}", true);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].line, 0);
    assert_eq!(hits[0].col, 1);
    assert_eq!(hits[1].line, 1);
    assert_eq!(hits[1].col, 1);
    let (out, n) = replace_all_document(&Document::from_str(text), "\u{1F600}", "*", true);
    assert_eq!(n, 2);
    assert_eq!(out, "a*b\nc*");
}

// ---------- CRLF 混合 ----------

#[test]
fn mixed_line_endings_detect_dominant() {
    // CRLF 多数 → CrLf
    assert_eq!(
        Document::from_str("a\r\nb\nc\r\n").line_ending(),
        LineEnding::CrLf
    );
    // LF 多数 → Lf
    assert_eq!(
        Document::from_str("a\rb\nc\n").line_ending(),
        LineEnding::Lf
    );
    // 平票 → Lf（严格多数判定，无多数即默认）
    assert_eq!(Document::from_str("a\r\nb\n").line_ending(), LineEnding::Lf);
    // 块尾悬置 \r（P19 跨块统计语义）：crlf 与 cr 平票、lf 为 0 → cr 胜出
    assert_eq!(Document::from_str("a\r\nb\r").line_ending(), LineEnding::Cr);
    // 孤立 \r（旧 Mac 行尾）多数 → Cr
    assert_eq!(
        Document::from_str("a\rb\rc\r").line_ending(),
        LineEnding::Cr
    );

    // 混合行尾文档的行数与逐行取数（ropey 按 \n / \r\n / \r 都断行；
    // len_lines = 换行数 + 1，末尾换行后的空行计入——Document 契约）
    let doc = Document::from_str("a\r\nb\nc\r\n");
    assert_eq!(doc.line_count(), 4);
    assert_eq!(doc.line_str(0), "a\r\n");
    assert_eq!(doc.line_str(1), "b\n");
    assert_eq!(doc.line_str(2), "c\r\n");
    assert_eq!(doc.line_str(3), "");
}

// ---------- 非法 UTF-8 / 空文件 / 二进制拒绝 ----------

#[test]
fn invalid_utf8_falls_back_to_gbk_and_pins_replacement() {
    let dir = scratch("utf8");

    // ① 合法 GBK 字节（「中文」= D6D0 CEC4）按 GBK 正确解码
    let gbk_path = dir.join("gbk.txt");
    std::fs::write(&gbk_path, [0xD6, 0xD0, 0xCE, 0xC4]).unwrap();
    let loaded = load_document_streaming(&gbk_path, |_| {}).unwrap();
    assert_eq!(loaded.encoding, "GBK");
    assert_eq!(loaded.doc.to_text(), "中文");

    // ② 非法 UTF-8（0xFF）短文件：替换率 1/13 远超二进制阈值（1%）→
    //    拒开而非 panic（与 NUL 同一保护伞，现有契约）
    let bad_path = dir.join("bad.txt");
    std::fs::write(&bad_path, b"hello \xFF world").unwrap();
    match load_document_streaming(&bad_path, |_| {}) {
        Err(CoreError::BinaryDetected { .. }) => {}
        other => panic!("高替换率文件必须按二进制拒开，实际 {other:?}"),
    }

    // ③ 长文里混入单个非法字节（1/300 < 1% 阈值）：不 panic，走 GBK
    //    解码降级，替换字符入文
    let mut long_bad = vec![b'a'; 300];
    long_bad[150] = 0xFF;
    let long_path = dir.join("long_bad.txt");
    std::fs::write(&long_path, &long_bad).unwrap();
    let loaded = load_document_streaming(&long_path, |_| {}).unwrap();
    assert_eq!(loaded.encoding, "GBK");
    assert!(
        loaded.doc.to_text().contains('\u{FFFD}'),
        "非法序列应解码为替换字符"
    );

    // ④ 含 NUL → 拒开（二进制检测），返回 BinaryDetected 而非 panic
    let nul_path = dir.join("nul.bin");
    std::fs::write(&nul_path, b"abc\0def").unwrap();
    match load_document_streaming(&nul_path, |_| {}) {
        Err(CoreError::BinaryDetected { .. }) => {}
        other => panic!("NUL 文件必须按二进制拒开，实际 {other:?}"),
    }

    // ⑤ 空文件：合法加载为空文档（扫描遍对空输入平凡成立）
    let empty_path = dir.join("empty.txt");
    std::fs::write(&empty_path, b"").unwrap();
    let loaded = load_document_streaming(&empty_path, |_| {}).unwrap();
    assert!(loaded.doc.is_empty());
    assert_eq!(loaded.encoding, "UTF-8");

    std::fs::remove_dir_all(&dir).ok();
}

// ---------- 编码 × 行尾：保存-重开 bytes 级相等（D1） ----------

/// D1：一次「重开 → 按认出的编码存回去」的**字节级**往返，覆盖
/// UTF-8 / UTF-8(BOM) / GBK × LF / CRLF 六格。
///
/// 源文件**不经本仓保存管线**生成：GBK 与 UTF-16 的字节由 `encoding_rs`
/// 直接产出，BOM 前缀是手写字面量。否则「写盘器与读盘器一起错」也能自洽
/// 通过，护栏就失去证据力。
///
/// 口径说明：字节相等的**前提是编码没变**。P67 规定「新载入的文件回到默认
/// UTF-8 偏好」（`Tab::save_encoding = None`，显式保存会给转码知情提示），
/// 故这里模拟的是「标签反查成落盘编码、用户没改编码」那条路——自动保存
/// 走的也是它（`autosave::autosave_encoding` 先认偏好、再认标签）。
///
/// UTF-16LE/BE 在 M1/E1 起有了共享编码模型与带 BOM 的写盘目标：宽编码
/// 单独一组钉住解码逐字相等、模型带 BOM 事实、按模型存回磁盘字节原样
/// 相等。app 菜单与自动保存是否开放 UTF-16 由 E2 决定；本用例只动 core。
#[test]
fn save_reopen_is_byte_identical_per_encoding_and_line_ending() {
    let dir = scratch("d1-byte-roundtrip");

    // (档名, 源字节, 期望标签, 期望正文, 反查编码)
    let utf8_lf = "第一行\nsecond 😀 line\n";
    let utf8_crlf = "第一行\r\nsecond 😀 line\r\n";
    let bom_lf = "BOM 内容 中文\n第二行\n";
    let bom_crlf = "BOM 内容 中文\r\n第二行\r\n";
    let gbk_lf = "简体中文 测试\n第二行\n";
    let gbk_crlf = "简体中文 测试\r\n第二行\r\n";

    let gbk = |text: &str| {
        let (bytes, _, had_errors) = encoding_rs::GBK.encode(text);
        assert!(!had_errors, "GBK 夹具必须可完全映射");
        bytes.into_owned()
    };
    let with_bom = |text: &str| {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(text.as_bytes());
        bytes
    };

    let cases: [(&str, Vec<u8>, &str, &str, SaveEncoding); 6] = [
        (
            "utf8-lf",
            utf8_lf.as_bytes().to_vec(),
            "UTF-8",
            utf8_lf,
            SaveEncoding::Utf8,
        ),
        (
            "utf8-crlf",
            utf8_crlf.as_bytes().to_vec(),
            "UTF-8",
            utf8_crlf,
            SaveEncoding::Utf8,
        ),
        (
            "utf8bom-lf",
            with_bom(bom_lf),
            "UTF-8(BOM)",
            bom_lf,
            SaveEncoding::Utf8Bom,
        ),
        (
            "utf8bom-crlf",
            with_bom(bom_crlf),
            "UTF-8(BOM)",
            bom_crlf,
            SaveEncoding::Utf8Bom,
        ),
        ("gbk-lf", gbk(gbk_lf), "GBK", gbk_lf, SaveEncoding::Gbk),
        (
            "gbk-crlf",
            gbk(gbk_crlf),
            "GBK",
            gbk_crlf,
            SaveEncoding::Gbk,
        ),
    ];

    for (tag, source, label, text, expected_encoding) in cases {
        let path = dir.join(format!("{tag}.txt"));
        std::fs::write(&path, &source).unwrap();

        let loaded = load_document_streaming(&path, |_| {}).unwrap();
        assert_eq!(loaded.encoding, label, "{tag}：编码标签");
        assert_eq!(loaded.doc.to_text(), text, "{tag}：重开正文必须逐字相等");
        let expected_eol = if text.contains("\r\n") {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        };
        assert_eq!(loaded.doc.line_ending(), expected_eol, "{tag}：主导行尾");

        let back = SaveEncoding::from_label(loaded.encoding)
            .unwrap_or_else(|| panic!("{tag}：标签 {label} 必须能反查落盘编码"));
        assert_eq!(back, expected_encoding, "{tag}：标签反查");

        save_document_encoded(&path, &loaded.doc, back).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            source,
            "{tag}：未编辑的页按认出的编码存回，磁盘字节必须与源文件逐个相等"
        );
    }

    // ---------- 宽编码：解码逐字相等，并按编码模型带 BOM 原样存回 ----------
    // (档名, 大端?, BOM, 期望标签, 正文)
    let wide: [(&str, bool, [u8; 2], &str, String); 4] = [
        (
            "utf16le-lf",
            false,
            [0xFF, 0xFE],
            "UTF-16LE",
            "宽编码 中文🚀\n第二行\n".to_owned(),
        ),
        (
            "utf16le-crlf",
            false,
            [0xFF, 0xFE],
            "UTF-16LE",
            "宽编码 中文🚀\r\n第二行\r\n".to_owned(),
        ),
        (
            "utf16be-lf",
            true,
            [0xFE, 0xFF],
            "UTF-16BE",
            "宽编码 中文🚀\n第二行\n".to_owned(),
        ),
        (
            "utf16be-crlf",
            true,
            [0xFE, 0xFF],
            "UTF-16BE",
            "宽编码 中文🚀\r\n第二行\r\n".to_owned(),
        ),
    ];

    for (tag, big_endian, bom, label, text) in wide {
        // 自己拼 UTF-16 字节：encoding_rs 的 `encode()` 对 UTF-16LE/BE 实际
        // 退回 UTF-8（WHATWG 没有定义 UTF-16 编码器，它如实回报第二项），
        // 拿它当夹具会产生「UTF-8 字节贴 UTF-16 BOM」的假样本。
        let mut source = bom.to_vec();
        for unit in text.encode_utf16() {
            source.extend_from_slice(&if big_endian {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }

        let path = dir.join(format!("{tag}.txt"));
        std::fs::write(&path, &source).unwrap();

        let loaded = load_document_streaming(&path, |_| {}).unwrap();
        assert_eq!(loaded.encoding, label, "{tag}：编码标签");
        assert_eq!(loaded.doc.to_text(), text, "{tag}：宽编码解码必须逐字相等");
        let expected_model = if big_endian {
            TextEncoding::Utf16Be { bom: true }
        } else {
            TextEncoding::Utf16Le { bom: true }
        };
        assert_eq!(
            loaded.encoding_model, expected_model,
            "{tag}：加载结果必须携带字节序与 BOM 事实"
        );
        let back = TextEncoding::from_label(loaded.encoding)
            .unwrap_or_else(|| panic!("{tag}：宽编码标签必须能反查模型"));
        assert_eq!(back, expected_model, "{tag}：标签反查");
        save_document_with_encoding(&path, &loaded.doc, back).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            source,
            "{tag}：UTF-16 带 BOM 存回后磁盘字节必须与源文件逐个相等"
        );
        let reopened = load_document_streaming(&path, |_| {}).unwrap();
        assert_eq!(reopened.encoding_model, expected_model);
        assert_eq!(
            reopened.doc.to_text(),
            text,
            "{tag}：存回后重开文本逐字相等"
        );
    }

    std::fs::remove_dir_all(&dir).ok();
}

// ---------- 重复加载 / 保存往返 ----------

#[test]
fn reload_same_file_yields_independent_documents() {
    let dir = scratch("reload");
    let path = dir.join("same.txt");
    std::fs::write(&path, "same-content\r\nsecond\r\n").unwrap();

    let a = load_document_streaming(&path, |_| {}).unwrap();
    let b = load_document_streaming(&path, |_| {}).unwrap();
    assert_eq!(a.encoding, "UTF-8");
    assert!(a.doc.content_eq(&b.doc), "同文件两次加载内容一致");
    assert_eq!(a.doc.line_ending(), LineEnding::CrLf);

    // 独立性：改 a 不影响 b（重复打开不共享可变状态）
    let mut a = a.doc;
    a.insert(0, "edited-");
    assert!(!a.content_eq(&b.doc));
    assert_eq!(b.doc.to_text(), "same-content\r\nsecond\r\n");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn save_roundtrip_preserves_content_and_dominant_eol() {
    let dir = scratch("roundtrip");
    let path = dir.join("roundtrip.txt");

    // CRLF 主导文档：保存 → 重载，内容与主导行尾都不转码（P9 契约）
    let doc = Document::from_str("第一行\r\nsecond 😀 line\r\n");
    editpad_core::save_document_atomic(&path, &doc).unwrap();
    let reloaded = load_document_streaming(&path, |_| {}).unwrap();
    assert!(reloaded.doc.content_eq(&doc));
    assert_eq!(reloaded.doc.line_ending(), LineEnding::CrLf);
    assert_eq!(reloaded.encoding, "UTF-8");

    std::fs::remove_dir_all(&dir).ok();
}

// ---------- M1/E1：统一编码模型与 UTF-16 写盘 ----------

/// 独立构造 UTF-16 夹具：手写 BOM 与大小端码元，不经过本仓保存管线。
/// `encoding_rs` 的 `encode()` 对 UTF-16 会退回 UTF-8，不能拿来当夹具。
fn utf16_fixture(text: &str, big_endian: bool, with_bom: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
    if with_bom {
        bytes.extend_from_slice(if big_endian {
            &[0xFE, 0xFF]
        } else {
            &[0xFF, 0xFE]
        });
    }
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        });
    }
    bytes
}

fn fixture_utf8(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

fn fixture_utf8_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

fn legacy_fixture(enc: &'static encoding_rs::Encoding, text: &str) -> Vec<u8> {
    let (bytes, _, had_errors) = enc.encode(text);
    assert!(!had_errors, "{}：夹具必须可完整编码", enc.name());
    bytes.into_owned()
}

fn fixture_gbk(text: &str) -> Vec<u8> {
    legacy_fixture(encoding_rs::GBK, text)
}

fn fixture_big5(text: &str) -> Vec<u8> {
    legacy_fixture(encoding_rs::BIG5, text)
}

fn fixture_shift_jis(text: &str) -> Vec<u8> {
    legacy_fixture(encoding_rs::SHIFT_JIS, text)
}

fn fixture_euc_jp(text: &str) -> Vec<u8> {
    legacy_fixture(encoding_rs::EUC_JP, text)
}

fn fixture_euc_kr(text: &str) -> Vec<u8> {
    legacy_fixture(encoding_rs::EUC_KR, text)
}

fn fixture_utf16le_bom(text: &str) -> Vec<u8> {
    utf16_fixture(text, false, true)
}

fn fixture_utf16be_bom(text: &str) -> Vec<u8> {
    utf16_fixture(text, true, true)
}

type FixtureFn = fn(&str) -> Vec<u8>;
type EncodingCase = (&'static str, &'static str, SaveEncoding, FixtureFn);

/// E1 字节级矩阵：旧七种 + UTF-16LE/BE × LF/CRLF，共 18 格。
///
/// 每格的源字节由 `encoding_rs` 或手写 UTF-16 独立构造；流式加载后的标签与
/// 编码模型必须与夹具一致；按该编码存回后磁盘字节必须逐个等于源字节。
#[test]
fn e1_nine_encodings_roundtrip_byte_identical_for_lf_and_crlf() {
    let dir = scratch("e1-nine-encodings");

    let cases: [EncodingCase; 9] = [
        (
            "utf8",
            "E1 UTF-8 中文 😀\n第二行",
            SaveEncoding::Utf8,
            fixture_utf8,
        ),
        (
            "utf8-bom",
            "E1 UTF-8 BOM 中文 😀\n第二行",
            SaveEncoding::Utf8Bom,
            fixture_utf8_bom,
        ),
        (
            "gbk",
            "简体中文 测试\n第二行",
            SaveEncoding::Gbk,
            fixture_gbk,
        ),
        (
            "big5",
            "繁體中文 測試\n第二行",
            SaveEncoding::Big5,
            fixture_big5,
        ),
        (
            "shift-jis",
            "日本語テスト\n第二行",
            SaveEncoding::ShiftJis,
            fixture_shift_jis,
        ),
        (
            "euc-jp",
            "日本語EUC\n第二行",
            SaveEncoding::EucJp,
            fixture_euc_jp,
        ),
        (
            "euc-kr",
            "한국어 테스트\n第二行",
            SaveEncoding::EucKr,
            fixture_euc_kr,
        ),
        (
            "utf16-le",
            "宽编码 中文 😀 🚀\n第二行",
            SaveEncoding::Utf16Le,
            fixture_utf16le_bom,
        ),
        (
            "utf16-be",
            "宽编码 中文 😀 🚀\n第二行",
            SaveEncoding::Utf16Be,
            fixture_utf16be_bom,
        ),
    ];

    for (name, lf_text, encoding, fixture) in cases {
        for (eol, text) in [
            ("lf", lf_text.to_owned()),
            ("crlf", lf_text.replace('\n', "\r\n")),
        ] {
            let tag = format!("{name}-{eol}");
            let model = encoding.text_encoding();
            let source = fixture(&text);
            let by_label = TextEncoding::from_label(model.label())
                .unwrap_or_else(|| panic!("{tag}：标签必须能反查模型"));
            assert_eq!(by_label, model, "{tag}：标签反查");
            let (decoded, had_errors) = model.decode(&source);
            assert!(!had_errors, "{tag}：独立夹具必须是合法 {name}");
            assert_eq!(decoded, text, "{tag}：模型解码逐字还原");

            // 写盘入口：旧 `SaveEncoding` 入口也能写出 UTF-16；E1 新增 write 能力。
            let out = dir.join(format!("{tag}-saved.txt"));
            save_document_encoded(&out, &Document::from_str(&text), encoding)
                .unwrap_or_else(|e| panic!("{tag}：保存失败 {e:?}"));
            assert_eq!(
                std::fs::read(&out).unwrap(),
                source,
                "{tag}：写出字节必须与独立夹具逐个相等"
            );

            // 自动嗅探只覆盖 BOM 的 UTF-16/UTF-8 与 GBK 兜底；传统 CJK 编码
            // 的“指定编码重读”是 E3，不在这里冒充自动路径。
            if matches!(name, "utf8" | "utf8-bom" | "gbk" | "utf16-le" | "utf16-be") {
                let path = dir.join(format!("{tag}.txt"));
                std::fs::write(&path, &source).unwrap();
                let loaded = load_document_streaming(&path, |_| {})
                    .unwrap_or_else(|e| panic!("{tag}：加载失败 {e:?}"));
                assert_eq!(loaded.encoding, model.label(), "{tag}：显示标签");
                assert_eq!(
                    loaded.encoding_model, model,
                    "{tag}：加载结果必须携带完整编码事实（族/字节序/BOM）"
                );
                assert_eq!(loaded.doc.to_text(), text, "{tag}：解码逐字还原");
                assert_eq!(
                    loaded.doc.line_ending(),
                    if eol == "crlf" {
                        LineEnding::CrLf
                    } else {
                        LineEnding::Lf
                    },
                    "{tag}：LF/CRLF 原样保留"
                );
                save_document_encoded(&path, &loaded.doc, encoding)
                    .unwrap_or_else(|e| panic!("{tag}：保存失败 {e:?}"));
                assert_eq!(
                    std::fs::read(&path).unwrap(),
                    source,
                    "{tag}：重开再存回后磁盘字节必须与独立夹具逐个相等"
                );
            }
        }
    }

    std::fs::remove_dir_all(&dir).ok();
}

/// E1 特殊正文：空串、CJK、emoji、代理对与混合行尾全部逐字节往返。
#[test]
fn e1_utf16_special_texts_and_no_bom_targets_roundtrip() {
    let dir = scratch("e1-utf16-specials");
    let texts = ["", "中文", "😀", "a🚀b𐐷c𤭢d", "行一\n行二\r\n行三\n"];

    for (big_endian, save_encoding, no_bom) in [
        (
            false,
            SaveEncoding::Utf16Le,
            TextEncoding::Utf16Le { bom: false },
        ),
        (
            true,
            SaveEncoding::Utf16Be,
            TextEncoding::Utf16Be { bom: false },
        ),
    ] {
        let with_bom = save_encoding.text_encoding();
        for (i, text) in texts.iter().enumerate() {
            let doc = Document::from_str(text);
            let path = dir.join(format!("{}-{i}.txt", save_encoding.label()));

            let notice = save_document_with_encoding(&path, &doc, with_bom).unwrap();
            assert_eq!(notice, Default::default(), "{i}：UTF-16 无不可映射字符");
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(
                bytes,
                utf16_fixture(text, big_endian, true),
                "{i}：BOM + 大小端码元必须逐字节相等"
            );
            let (decoded, had_errors) = with_bom.decode(&bytes);
            assert!(!had_errors, "{i}：合法 UTF-16 不得有替换错误");
            assert_eq!(decoded, *text, "{i}：模型解码还原");

            let loaded = load_document_streaming(&path, |_| {}).unwrap();
            assert_eq!(loaded.encoding, with_bom.label());
            assert_eq!(loaded.encoding_model, with_bom);
            assert_eq!(loaded.doc.to_text(), *text, "{i}：流式加载还原");

            // 模型也能表示并写出无 BOM 的 UTF-16（显式指定时才省略 BOM）。
            let no_bom_path = dir.join(format!("{}-{i}-nobom.txt", save_encoding.label()));
            save_document_with_encoding(&no_bom_path, &doc, no_bom).unwrap();
            let no_bom_bytes = std::fs::read(&no_bom_path).unwrap();
            assert_eq!(
                no_bom_bytes,
                utf16_fixture(text, big_endian, false),
                "{i}：显式无 BOM 目标不得偷偷加 BOM"
            );
            let (decoded_no_bom, had_errors) = no_bom.decode(&no_bom_bytes);
            assert!(!had_errors);
            assert_eq!(decoded_no_bom, *text, "{i}：无 BOM 显式解码还原");
        }
    }

    std::fs::remove_dir_all(&dir).ok();
}

/// E1 跨块：大文档跨多个 rope 块与 64KB 写缓冲，代理对/emoji/CJK/CRLF 不得截断或错位。
#[test]
fn e1_utf16_cross_chunk_surrogates_and_buffered_writes_are_exact() {
    let dir = scratch("e1-utf16-cross-chunk");
    let mut text = String::new();
    for i in 0..3_000 {
        text.push_str("中文🙂🚀 line ");
        text.push_str(&i.to_string());
        text.push_str(if i % 3 == 0 { "\r\n" } else { "\n" });
    }
    let doc = Document::from_str(&text);
    assert!(
        doc.chunks().count() > 8,
        "夹具自证：必须跨多个 rope 块，实际 {}",
        doc.chunks().count()
    );

    for (encoding, big_endian) in [
        (TextEncoding::Utf16Le { bom: true }, false),
        (TextEncoding::Utf16Be { bom: true }, true),
    ] {
        let path = dir.join(format!("{}.txt", encoding.label()));
        save_document_with_encoding(&path, &doc, encoding).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let expected = utf16_fixture(&text, big_endian, true);
        assert!(
            expected.len() > 64 * 1024,
            "夹具自证：UTF-16 字节数须超过 64KB 写缓冲，实际 {}",
            expected.len()
        );
        assert_eq!(bytes, expected, "跨块写盘必须逐字节完整，尾部不得截断");

        // 🚀 = U+1F680 ⇒ UTF-16 代理对 D83D DE80（大小端各自换序）。
        let surrogates: [u8; 4] = if big_endian {
            [0xD8, 0x3D, 0xDE, 0x80]
        } else {
            [0x3D, 0xD8, 0x80, 0xDE]
        };
        assert!(
            bytes.windows(4).any(|w| w == surrogates),
            "emoji 必须按完整代理对写入"
        );
        let (decoded, had_errors) = encoding.decode(&bytes);
        assert!(!had_errors);
        assert_eq!(decoded, text, "模型解码跨块内容还原");

        let loaded = load_document_streaming(&path, |_| {}).unwrap();
        assert_eq!(loaded.encoding_model, encoding);
        assert_eq!(loaded.doc.to_text(), text, "流式加载跨块内容还原");
    }

    std::fs::remove_dir_all(&dir).ok();
}

/// M1/E2：菜单/标签反查全集扩到九种；UTF-16LE/BE 带 BOM 写盘目标可反查。
#[test]
fn e2_save_encoding_surface_includes_utf16_write_targets() {
    assert_eq!(SaveEncoding::ALL.len(), 9, "M1/E2 编码菜单全集含 UTF-16");
    assert_eq!(SaveEncoding::ALL_TARGETS, SaveEncoding::ALL);
    assert_eq!(
        SaveEncoding::from_label("UTF-16LE"),
        Some(SaveEncoding::Utf16Le)
    );
    assert_eq!(
        SaveEncoding::from_label("UTF-16BE"),
        Some(SaveEncoding::Utf16Be)
    );
    assert_eq!(
        SaveEncoding::Utf16Le.text_encoding(),
        TextEncoding::Utf16Le { bom: true }
    );
    assert_eq!(
        SaveEncoding::Utf16Be.text_encoding(),
        TextEncoding::Utf16Be { bom: true }
    );
    assert_eq!(TextEncoding::ALL.len(), 9);
    assert_eq!(
        TextEncoding::Utf16Le { bom: true }.byte_order(),
        Some(ByteOrder::Little)
    );
    assert_eq!(
        TextEncoding::Utf16Be { bom: true }.byte_order(),
        Some(ByteOrder::Big)
    );
}

/// E1：一次性 `decode()` 与流式加载共用同一编码模型（标签只是模型的显示）。
#[test]
fn e1_decode_exposes_model_facts_for_utf16_utf8_bom_and_binary() {
    let text = "中文😀\r\n尾行";

    let utf16le = utf16_fixture(text, false, true);
    let loaded = decode(&utf16le);
    assert!(!loaded.is_binary);
    assert_eq!(loaded.encoding, "UTF-16LE");
    assert_eq!(loaded.encoding_model, Some(TextEncoding::UTF16LE));
    assert_eq!(loaded.text, text);

    let utf16be = utf16_fixture(text, true, true);
    let loaded = decode(&utf16be);
    assert_eq!(loaded.encoding_model, Some(TextEncoding::UTF16BE));
    assert_eq!(loaded.text, text);

    let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_bom.extend_from_slice("文字\n".as_bytes());
    let loaded = decode(&utf8_bom);
    assert_eq!(loaded.encoding_model, Some(TextEncoding::UTF8_BOM));
    assert_eq!(loaded.text, "文字\n");

    let loaded = decode(&fixture_gbk("简体中文"));
    assert_eq!(loaded.encoding_model, Some(TextEncoding::Gbk));
    assert_eq!(loaded.text, "简体中文");

    let binary = decode(b"abc\0def");
    assert!(binary.is_binary);
    assert_eq!(binary.encoding, "binary");
    assert_eq!(binary.encoding_model, None, "二进制没有文本编码身份");
}
