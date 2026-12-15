//! 共享文本编码模型（M1/E1）：编码身份 = 编码族 + 字节序 + BOM 事实。
//!
//! 标签只负责显示与兼容旧清单/状态栏；字节序（UTF-16LE/BE）由枚举变体直接
//! 表达，BOM 则是独立的 `bom` 事实——同一个 UTF-16LE 可以有带 BOM 与不带 BOM
//! 两种状态，二者显示标签相同，但写盘字节不同。加载、保存、测试都以本模型
//! 为准，不再各写一份散落字符串。

use std::borrow::Cow;

use encoding_rs::{BIG5, EUC_JP, EUC_KR, GBK, SHIFT_JIS, UTF_16BE, UTF_16LE, UTF_8};

/// UTF-16 的字节序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ByteOrder {
    /// 小端：`中` U+4E2D → `2D 4E`。
    Little,
    /// 大端：`中` U+4E2D → `4E 2D`。
    Big,
}

/// 一个具体文本编码身份（编码族 + 字节序 + BOM 事实）。
///
/// * UTF-8 / UTF-16 的 `bom` 表示“带不带 BOM”；传统 CJK 编码没有 BOM 变体。
/// * [`TextEncoding::label`] 是显示名称；UTF-16 的标签沿用 loader 既有口径
///   （`UTF-16LE` / `UTF-16BE`，不带 BOM 字样），BOM 事实单独从 [`Self::bom`]
///   读取，不让标签承担它表达不了的信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    /// UTF-8，可带 BOM。
    Utf8 {
        bom: bool,
    },
    /// UTF-16 小端，可带 BOM。
    Utf16Le {
        bom: bool,
    },
    /// UTF-16 大端，可带 BOM。
    Utf16Be {
        bom: bool,
    },
    Gbk,
    Big5,
    ShiftJis,
    EucJp,
    EucKr,
}

impl TextEncoding {
    /// UTF-8 无 BOM（默认保存目标）。
    pub const UTF8: Self = Self::Utf8 { bom: false };
    /// UTF-8 带 BOM。
    pub const UTF8_BOM: Self = Self::Utf8 { bom: true };
    /// UTF-16LE 带 BOM（推荐写入目标）。
    pub const UTF16LE: Self = Self::Utf16Le { bom: true };
    /// UTF-16LE 不带 BOM。
    pub const UTF16LE_NO_BOM: Self = Self::Utf16Le { bom: false };
    /// UTF-16BE 带 BOM（推荐写入目标）。
    pub const UTF16BE: Self = Self::Utf16Be { bom: true };
    /// UTF-16BE 不带 BOM。
    pub const UTF16BE_NO_BOM: Self = Self::Utf16Be { bom: false };
    pub const GBK: Self = Self::Gbk;
    pub const BIG5: Self = Self::Big5;
    pub const SHIFT_JIS: Self = Self::ShiftJis;
    pub const EUC_JP: Self = Self::EucJp;
    pub const EUC_KR: Self = Self::EucKr;

    /// 显示/标签全集：旧七种 + UTF-16LE/BE（规范目标为带 BOM）。
    /// 无 BOM 的 UTF-16 与带 BOM 共用标签，不列入这个反查表；要表示无 BOM
    /// 事实请直接构造对应变体。
    pub const ALL: [TextEncoding; 9] = [
        Self::UTF8,
        Self::UTF8_BOM,
        Self::GBK,
        Self::BIG5,
        Self::SHIFT_JIS,
        Self::EUC_JP,
        Self::EUC_KR,
        Self::UTF16LE,
        Self::UTF16BE,
    ];

    /// BOM 事实：该身份是否带 BOM。
    pub const fn bom(self) -> bool {
        match self {
            Self::Utf8 { bom } | Self::Utf16Le { bom } | Self::Utf16Be { bom } => bom,
            Self::Gbk | Self::Big5 | Self::ShiftJis | Self::EucJp | Self::EucKr => false,
        }
    }

    /// UTF-16 的字节序；非 UTF-16 返回 `None`。
    pub const fn byte_order(self) -> Option<ByteOrder> {
        match self {
            Self::Utf16Le { .. } => Some(ByteOrder::Little),
            Self::Utf16Be { .. } => Some(ByteOrder::Big),
            _ => None,
        }
    }

    /// 写盘时要落下的 BOM 前缀；不带 BOM 或该编码没有 BOM 时返回 `None`。
    pub const fn bom_bytes(self) -> Option<&'static [u8]> {
        if !self.bom() {
            return None;
        }
        match self {
            Self::Utf8 { .. } => Some(&[0xEF, 0xBB, 0xBF]),
            Self::Utf16Le { .. } => Some(&[0xFF, 0xFE]),
            Self::Utf16Be { .. } => Some(&[0xFE, 0xFF]),
            _ => None,
        }
    }

    /// 状态栏/提示/会话标签用的规范显示名。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Utf8 { bom: false } => "UTF-8",
            Self::Utf8 { bom: true } => "UTF-8(BOM)",
            Self::Utf16Le { .. } => "UTF-16LE",
            Self::Utf16Be { .. } => "UTF-16BE",
            Self::Gbk => "GBK",
            Self::Big5 => "Big5",
            Self::ShiftJis => "Shift_JIS",
            Self::EucJp => "EUC-JP",
            Self::EucKr => "EUC-KR",
        }
    }

    /// 标签反查。UTF-16 的标签不区分 BOM：反查得到规范的带 BOM 目标；
    /// 未知/大小写不符的标签返回 `None`（不悄悄退回 UTF-8）。
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "UTF-8" => Some(Self::UTF8),
            "UTF-8(BOM)" => Some(Self::UTF8_BOM),
            "UTF-16LE" => Some(Self::UTF16LE),
            "UTF-16BE" => Some(Self::UTF16BE),
            "GBK" => Some(Self::Gbk),
            "Big5" => Some(Self::Big5),
            "Shift_JIS" => Some(Self::ShiftJis),
            "EUC-JP" => Some(Self::EucJp),
            "EUC-KR" => Some(Self::EucKr),
            _ => None,
        }
    }

    /// 底层解码/编码器（UTF-16 族也在这里映射到对应大小端）。
    pub const fn codec(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 { .. } => UTF_8,
            Self::Utf16Le { .. } => UTF_16LE,
            Self::Utf16Be { .. } => UTF_16BE,
            Self::Gbk => GBK,
            Self::Big5 => BIG5,
            Self::ShiftJis => SHIFT_JIS,
            Self::EucJp => EUC_JP,
            Self::EucKr => EUC_KR,
        }
    }

    /// 按这个编码身份解码一段字节（容错替换）。
    ///
    /// 若身份带 BOM 且输入以对应 BOM 开头，先剥掉该前缀再解码；无 BOM 身份
    /// 按原样解码（开头的 U+FEFF 会作为正文保留）。返回（文本, 是否发生替换
    /// 错误）。流式加载仍走 loader 自己的分块状态机与二进制判据；本方法供
    /// 显式解码入口与字节级还原测试使用。
    pub fn decode<'a>(&self, bytes: &'a [u8]) -> (Cow<'a, str>, bool) {
        let body = match self.bom_bytes() {
            Some(bom) if bytes.starts_with(bom) => &bytes[bom.len()..],
            _ => bytes,
        };
        self.codec().decode_without_bom_handling(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_roundtrip_uniquely_over_the_whole_model() {
        assert_eq!(TextEncoding::ALL.len(), 9, "旧七种 + UTF-16LE/BE");
        let mut labels: Vec<&str> = Vec::new();
        for e in TextEncoding::ALL {
            let l = e.label();
            assert_eq!(
                TextEncoding::from_label(l),
                Some(e),
                "标签 {l:?} 必须反查回 {e:?}"
            );
            assert!(!labels.contains(&l), "标签 {l:?} 重复");
            labels.push(l);
        }
        for bad in [
            "",
            "utf-8",
            "UTF8",
            "UTF-7",
            "gbk",
            "GB2312",
            "未知编码",
            "UTF-16",
        ] {
            assert_eq!(TextEncoding::from_label(bad), None, "{bad:?} 不该被认出来");
        }
    }

    #[test]
    fn endianness_and_bom_are_explicit_facts() {
        let le = TextEncoding::Utf16Le { bom: true };
        let le_no_bom = TextEncoding::Utf16Le { bom: false };
        let be = TextEncoding::Utf16Be { bom: true };
        let be_no_bom = TextEncoding::Utf16Be { bom: false };
        assert_eq!(le.byte_order(), Some(ByteOrder::Little));
        assert_eq!(be.byte_order(), Some(ByteOrder::Big));
        assert_eq!(le.bom_bytes(), Some(&[0xFF, 0xFE][..]));
        assert_eq!(be.bom_bytes(), Some(&[0xFE, 0xFF][..]));
        assert_eq!(le_no_bom.bom_bytes(), None);
        assert_eq!(be_no_bom.bom_bytes(), None);
        assert_eq!(le.label(), "UTF-16LE");
        assert_eq!(le_no_bom.label(), "UTF-16LE", "标签不承担 BOM 事实");
        assert_eq!(be.label(), "UTF-16BE");
        assert_eq!(
            TextEncoding::UTF8_BOM.bom_bytes(),
            Some(&[0xEF, 0xBB, 0xBF][..])
        );
        assert_eq!(TextEncoding::UTF8.bom_bytes(), None);
        assert_eq!(TextEncoding::Gbk.byte_order(), None);
        assert!(!TextEncoding::Gbk.bom());
    }

    #[test]
    fn decode_honors_bom_fact_and_restores_surrogates() {
        let text = "中文😀🚀\r\n第二行";
        let mut le_bytes = vec![0xFF, 0xFE];
        let mut be_bytes = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            le_bytes.extend_from_slice(&unit.to_le_bytes());
            be_bytes.extend_from_slice(&unit.to_be_bytes());
        }
        let (decoded_le, err_le) = TextEncoding::UTF16LE.decode(&le_bytes);
        let (decoded_be, err_be) = TextEncoding::UTF16BE.decode(&be_bytes);
        assert!(!err_le && !err_be);
        assert_eq!(decoded_le, text);
        assert_eq!(decoded_be, text);
        // 显式无 BOM 身份：BOM 字节会被当作正文 U+FEFF，而不是偷偷剥掉。
        let (decoded_no_bom, _) = TextEncoding::Utf16Le { bom: false }.decode(&le_bytes);
        assert!(decoded_no_bom.starts_with('\u{FEFF}'));
        // 带 BOM 身份遇到没有 BOM 的输入也能解码。
        let no_bom_bytes = &le_bytes[2..];
        let (decoded_plain, err) = TextEncoding::UTF16LE.decode(no_bom_bytes);
        assert!(!err);
        assert_eq!(decoded_plain, text);
    }
}
