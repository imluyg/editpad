//! 快照增量纯函数层（设计稿卡 1）的公共 API 护栏：diff ↔ 段编解码 ↔ 重放对拍，
//! 以及坏边界 / 损坏段 / 随机编辑序列的字节级一致性。

use editpad_core::snapshot_delta::{
    apply_delta, apply_deltas, decode_segment, diff_documents, encode_segment, DeltaError, DeltaOp,
    DELTA_MAX_BYTES, SEGMENT_MAX_BYTES,
};
use editpad_core::Document;

fn doc(text: &str) -> Document {
    Document::from_str(text)
}

/// 一份 base 与一份 current：diff 结果可应用到 base 上得到与 current 逐字节相同的文本，
/// 且经段文件编码 → 解码往返后仍相等、仍可应用。
fn assert_roundtrip(base: &Document, current: &Document) {
    let op = diff_documents(base, current);
    let mut replay = base.clone();
    apply_delta(&mut replay, &op).expect("diff 结果必须可应用");
    assert_eq!(replay.to_text(), current.to_text(), "op={op:?}");
    let seg = encode_segment(std::slice::from_ref(&op)).expect("单条增量应可编码");
    let ops = decode_segment(&seg).expect("自编段应可解码");
    assert_eq!(ops, vec![op]);
    let mut decoded_replay = base.clone();
    apply_deltas(&mut decoded_replay, &ops).expect("解码后的段应可应用");
    assert_eq!(decoded_replay.to_text(), current.to_text());
}

#[test]
fn known_edits_roundtrip_through_diff_and_segment() {
    let base = doc("第一行 中文\r\nsecond 🚀 line\n\ttab 尾");
    let cases = [
        "第一行 中文\r\nsecond 🚀 line\n\ttab 尾",
        "X第一行 中文\r\nsecond 🚀 line\n\ttab 尾",
        "第一行 中文\r\nsecond 🚀 line\n\ttab 尾!",
        "第一行 second 🚀 line\n\ttab 尾",
        "第一行 中文\r\nsecond 🚀 line\n",
        "",
        "全新的文档",
        "第一行 中文\r\nsecond 🚀 line\n\ttab 尾尾尾尾尾尾\n新行",
    ];
    for case in cases {
        assert_roundtrip(&base, &doc(case));
    }
    let empty = doc("");
    assert_roundtrip(&empty, &base);
    assert_roundtrip(&empty, &empty);

    // 相同文档：退化为空操作，不误删、长度仍落在文末
    let same = diff_documents(&base, &base);
    assert_eq!(same.remove, 0);
    assert!(same.insert.is_empty());
    assert_eq!(same.offset, base.text_len_bytes() as u64);
}

#[test]
fn diff_roundtrips_when_codepoints_share_utf8_leading_or_trailing_bytes() {
    // 不同字符的 UTF-8 编码可以共享前导字节或尾随续字节。diff 的公共前缀/后缀
    // 必须退到字符边界，不能把偏移或插入切片落在码点中间。
    let cases = [
        ("中", "一"),       // E4 B8 AD / E4 B8 80：共享前导 E4 B8
        ("é", "è"),         // C3 A9 / C3 A8：共享前导 C3
        ("中", "\u{4e6d}"), // E4 B8 AD / E4 B9 AD：同时共享首尾字节
        ("中", "\u{00ad}"), // E4 B8 AD / C2 AD：只共享尾随 AD
        ("a中b", "a一b"),
        ("a中b", "a\u{00ad}b"),
    ];
    for (from, to) in cases {
        let base = doc(from);
        let current = doc(to);
        let op = diff_documents(&base, &current);
        let base_text = base.to_text();
        assert!(
            base_text.is_char_boundary(op.offset as usize),
            "{from:?} -> {to:?}: offset={} 落在字符中间",
            op.offset
        );
        let end = op.offset + op.remove;
        assert!(
            base_text.is_char_boundary(end as usize),
            "{from:?} -> {to:?}: end={end} 落在字符中间"
        );
        assert_roundtrip(&base, &current);
    }
}

#[test]
fn diff_is_a_single_hunk_covering_only_the_changed_span() {
    let op = diff_documents(&doc("abcdef"), &doc("abXYZef"));
    assert_eq!((op.offset, op.remove, op.insert.as_str()), (2, 2, "XYZ"));

    let op = diff_documents(&doc("abc"), &doc("Xabc"));
    assert_eq!((op.offset, op.remove, op.insert.as_str()), (0, 0, "X"));
    let op = diff_documents(&doc("abc"), &doc("ab"));
    assert_eq!((op.offset, op.remove, op.insert.as_str()), (2, 1, ""));

    let old = doc("中🚀");
    let op = diff_documents(&old, &doc("尾"));
    assert_eq!(
        (op.offset, op.remove, op.insert.as_str()),
        (0, old.text_len_bytes() as u64, "尾")
    );
    let op = diff_documents(&doc("ab"), &doc(""));
    assert_eq!((op.offset, op.remove, op.insert.as_str()), (0, 2, ""));
    let op = diff_documents(&doc(""), &doc("中"));
    assert_eq!((op.offset, op.remove, op.insert.as_str()), (0, 0, "中"));
    // changed_bytes 是插入 + 删除，不是只算插入
    assert_eq!(op.changed_bytes(), 3);
}

#[test]
fn apply_rejects_bad_ranges_and_non_boundaries_without_touching_the_doc() {
    // 字节边界：0, 1, 4, 5（中占 3 字节）
    let mut d = doc("a中b");
    let original = d.to_text();
    let bad = [
        (
            DeltaOp {
                offset: 2,
                remove: 0,
                insert: "x".into(),
            },
            DeltaError::NotCharBoundary { offset: 2 },
        ),
        (
            DeltaOp {
                offset: 0,
                remove: 2,
                insert: "x".into(),
            },
            DeltaError::NotCharBoundary { offset: 2 },
        ),
        (
            DeltaOp {
                offset: 5,
                remove: 1,
                insert: String::new(),
            },
            DeltaError::OffsetOutOfRange {
                offset: 5,
                remove: 1,
                len: 5,
            },
        ),
        (
            DeltaOp {
                offset: u64::MAX,
                remove: 1,
                insert: String::new(),
            },
            DeltaError::OffsetOutOfRange {
                offset: u64::MAX,
                remove: 1,
                len: 5,
            },
        ),
    ];
    for (op, err) in bad {
        assert_eq!(apply_delta(&mut d, &op), Err(err), "op={op:?}");
        assert_eq!(d.to_text(), original, "失败不得改文档");
    }
    assert_eq!(
        apply_delta(
            &mut d,
            &DeltaOp {
                offset: 1,
                remove: 3,
                insert: "🚀".into()
            }
        ),
        Ok(())
    );
    assert_eq!(d.to_text(), "a🚀b");
}

#[test]
fn apply_deltas_keeps_the_valid_prefix_on_failure() {
    let mut d = doc("abc");
    let ops = [
        DeltaOp {
            offset: 1,
            remove: 0,
            insert: "X".into(),
        },
        DeltaOp {
            offset: 99,
            remove: 0,
            insert: "Y".into(),
        },
    ];
    assert!(matches!(
        apply_deltas(&mut d, &ops),
        Err(DeltaError::OffsetOutOfRange { .. })
    ));
    assert_eq!(d.to_text(), "aXbc");
}

#[test]
fn segment_codec_survives_roundtrip_and_detects_corruption() {
    let ops = vec![
        DeltaOp {
            offset: 3,
            remove: 2,
            insert: "中🚀".into(),
        },
        DeltaOp {
            offset: 10,
            remove: 0,
            insert: "x".into(),
        },
        DeltaOp {
            offset: 0,
            remove: 5,
            insert: String::new(),
        },
    ];
    let seg = encode_segment(&ops).unwrap();
    assert_eq!(decode_segment(&seg).unwrap(), ops);
    assert!(seg.len() <= SEGMENT_MAX_BYTES);

    // 任一单字节翻转 / 任一截断都必须被拒（不得 panic、不得解出半份内容）
    for i in 0..seg.len() {
        let mut bad = seg.clone();
        bad[i] ^= 0x01;
        assert!(decode_segment(&bad).is_err(), "第 {i} 字节翻转后仍解出");
    }
    for cut in 0..seg.len() {
        assert!(
            decode_segment(&seg[..cut]).is_err(),
            "截断到 {cut} 字节仍解出"
        );
    }

    let mut bad = seg.clone();
    bad[0] = b'X';
    assert_eq!(decode_segment(&bad), Err(DeltaError::BadMagic));
    let mut bad = seg.clone();
    bad[8] = 9;
    assert_eq!(decode_segment(&bad), Err(DeltaError::UnsupportedVersion(9)));
    let mut bad = seg.clone();
    let last = bad.len() - 1;
    bad[last] ^= 0xFF;
    assert_eq!(decode_segment(&bad), Err(DeltaError::BadFileChecksum));

    let oversized = vec![0u8; SEGMENT_MAX_BYTES + 1];
    assert_eq!(
        decode_segment(&oversized),
        Err(DeltaError::TooLarge {
            len: SEGMENT_MAX_BYTES + 1,
            max: SEGMENT_MAX_BYTES
        })
    );
    // 段文件上限是 SEGMENT_MAX_BYTES（hunk 上限 + 头尾余量）：插入体本身达到上限即超。
    // 单 hunk 的 `insert + remove <= DELTA_MAX_BYTES` 由写侧用 changed_bytes() 另行把关。
    let too_big = DeltaOp {
        offset: 0,
        remove: 0,
        insert: "x".repeat(SEGMENT_MAX_BYTES),
    };
    assert!(matches!(
        encode_segment(&[too_big]),
        Err(DeltaError::TooLarge { .. })
    ));
    let at_limit = DeltaOp {
        offset: 0,
        remove: DELTA_MAX_BYTES,
        insert: String::new(),
    };
    assert_eq!(at_limit.changed_bytes(), DELTA_MAX_BYTES);
    let empty = encode_segment(&[]).unwrap();
    assert_eq!(decode_segment(&empty).unwrap(), Vec::<DeltaOp>::new());
}

/// XorShift64：与既有模糊对拍同一套零依赖 PRNG。
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

fn boundaries(s: &str) -> Vec<usize> {
    let mut v: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    v.push(s.len());
    v
}

fn random_text(rng: &mut Rng) -> String {
    const TOKENS: &[&str] = &[
        "a", "Z", "9", "中", "文", "🚀", "é", " ", "\t", "\n", "\r\n",
    ];
    let n = rng.below(6);
    let mut out = String::new();
    for _ in 0..n {
        out.push_str(TOKENS[rng.below(TOKENS.len())]);
    }
    out
}

fn replay_random_edit_sequence(seed: u64, steps: usize) {
    let mut rng = Rng::new(seed);
    let mut model = String::from("起始 内容\r\n🚀\n");
    let base_doc = doc(&model);
    let mut prev_doc = doc(&model);
    let mut chain_doc = doc(&model);
    for step in 0..steps {
        let bounds = boundaries(&model);
        match rng.below(10) {
            0..=4 => {
                let pos = bounds[rng.below(bounds.len())];
                let text = random_text(&mut rng);
                model.insert_str(pos, &text);
            }
            5..=8 if !model.is_empty() => {
                let a = bounds[rng.below(bounds.len())];
                let b = bounds[rng.below(bounds.len())];
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                model.replace_range(lo..hi, "");
            }
            _ => {
                model = random_text(&mut rng);
            }
        }
        if model.len() > 6000 {
            let mut cut = 1024usize;
            while cut > 0 && !model.is_char_boundary(cut) {
                cut -= 1;
            }
            model.truncate(cut);
        }
        let current = doc(&model);

        // 1) 从最初 base 一次性 diff：覆盖“累计多点修改被合成单 hunk”的路径
        let from_base = diff_documents(&base_doc, &current);
        let mut replay = base_doc.clone();
        apply_delta(&mut replay, &from_base)
            .unwrap_or_else(|e| panic!("seed={seed} step={step} 应用失败：{e} op={from_base:?}"));
        assert_eq!(
            replay.to_text(),
            model,
            "seed={seed} step={step} op={from_base:?}"
        );

        // 2) 从上一状态 diff → 编码 → 解码 → 链式重放（增量段累积路径）
        let delta = diff_documents(&prev_doc, &current);
        let seg = encode_segment(std::slice::from_ref(&delta)).expect("编码增量段");
        let back = decode_segment(&seg).expect("解码增量段");
        assert_eq!(back, vec![delta]);
        apply_deltas(&mut chain_doc, &back).expect("链式应用增量段");
        assert_eq!(
            chain_doc.to_text(),
            model,
            "seed={seed} step={step} 链式重放"
        );
        prev_doc = current;
    }
}

#[test]
fn random_edit_sequences_replay_byte_exact_through_segments() {
    for seed in [
        0x9E37_79B9_7F4A_7C15u64,
        0xD1B5_4A32_D192_ED03,
        0x1234_5678_9ABC_DEF1,
    ] {
        replay_random_edit_sequence(seed, 900);
    }
}

/// 设计稿验收：单种子 10 000 步（与上面的 3×900 步互补，覆盖长链累积）。
#[test]
fn ten_thousand_random_edits_replay_byte_exact_through_segments() {
    replay_random_edit_sequence(0xA5A5_5A5A_F00D_BEEF, 10_000);
}
