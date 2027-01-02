//! 大文件增量快照的纯函数层（设计稿“卡 1”）：单 hunk 文档 diff、段文件编解码、
//! 按字节区间应用。
//!
//! 设计见 `docs/large-file-snapshot-design.md` §3.2 / §3.4：
//! - [`diff_documents`] 给出“把 base 变成 current”的单条 UTF-8 字节区间替换；
//! - 段文件 v1（小端）：header(magic + u16 版本 + u16 保留) + 若干
//!   record(offset/remove/insert_len/insert_bytes/record_crc32) +
//!   trailer(record_count + file_crc32)；
//! - [`apply_delta`] 校验越界与字符边界后再改 [`Document`]；单条失败不改文档，
//!   [`apply_deltas`] 失败时保留此前已成功应用的有效前缀。
//!
//! 本模块不碰文件系统，也不决定“何时写段 / 何时整页压实”——那是会话层（卡 2）
//! 与 app 心跳（卡 3）的职责。

use std::fmt;

use crate::document::Document;

/// 段文件魔数（8 字节）。
pub const DELTA_MAGIC: [u8; 8] = *b"EPDJRN01";
/// 段文件格式版本。
pub const DELTA_FORMAT_VERSION: u16 = 1;
/// 一个增量 hunk 的 `insert + remove` 字节上限（默认 4 MiB）。
pub const DELTA_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// 段文件字节上限：hunk 上限再加头尾与记录头余量。
pub const SEGMENT_MAX_BYTES: usize = DELTA_MAX_BYTES as usize + 1024;

const HEADER_BYTES: usize = 12;
const TRAILER_BYTES: usize = 8;
/// offset(8) + remove(8) + insert_len(8)
const RECORD_FIXED_BYTES: usize = 24;
const RECORD_CRC_BYTES: usize = 4;

/// 一条“把当前内容的 `[offset, offset + remove)` 字节区间替换为 `insert`”的增量操作。
///
/// `offset`/`remove` 以 UTF-8 字节计，`offset` 以“应用本条记录之前”的状态为准。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeltaOp {
    /// UTF-8 字节偏移（必须落在字符边界）。
    pub offset: u64,
    /// 删除的字节数（0 = 纯插入）。
    pub remove: u64,
    /// 插入的文本（空 = 纯删除）。
    pub insert: String,
}

impl DeltaOp {
    /// 本 hunk 的改动量（删除 + 插入字节），用于“写段还是整页”的判定。
    pub fn changed_bytes(&self) -> u64 {
        self.remove.saturating_add(self.insert.len() as u64)
    }
}

/// 增量层错误（编解码与重放共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeltaError {
    /// 段文件（或待编码内容）超过 [`SEGMENT_MAX_BYTES`]。
    TooLarge {
        /// 实际（或将要）占用的字节数。
        len: usize,
        /// 上限。
        max: usize,
    },
    /// 魔数不符。
    BadMagic,
    /// 版本号不是 [`DELTA_FORMAT_VERSION`]。
    UnsupportedVersion(u16),
    /// 保留字段非零。
    BadReserved(u16),
    /// 段文件太短，或在记录中途结束。
    Truncated,
    /// 文件级 CRC32 不符。
    BadFileChecksum,
    /// 某条记录的 CRC32 不符。
    BadRecordChecksum,
    /// 记录里的插入文本不是合法 UTF-8。
    InvalidUtf8,
    /// 记录数与内容不符（尾部后仍有多余字节，或记录数对不上）。
    TrailingBytes,
    /// 记录数超过 `u32` 上限。
    TooManyRecords,
    /// `offset + remove` 越界或算术溢出。
    OffsetOutOfRange {
        /// 记录里的起始字节偏移。
        offset: u64,
        /// 记录里的删除字节数。
        remove: u64,
        /// 应用前的文档字节长度。
        len: u64,
    },
    /// 偏移没有落在 UTF-8 字符边界上。
    NotCharBoundary {
        /// 出问题的字节偏移。
        offset: u64,
    },
}

impl fmt::Display for DeltaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeltaError::TooLarge { len, max } => write!(f, "增量段过大：{len} > {max} 字节"),
            DeltaError::BadMagic => write!(f, "不是增量段文件（魔数不符）"),
            DeltaError::UnsupportedVersion(v) => write!(f, "不支持的增量段版本：{v}"),
            DeltaError::BadReserved(v) => write!(f, "增量段保留字段非零：{v}"),
            DeltaError::Truncated => write!(f, "增量段被截断"),
            DeltaError::BadFileChecksum => write!(f, "增量段文件校验和不符"),
            DeltaError::BadRecordChecksum => write!(f, "增量段记录校验和不符"),
            DeltaError::InvalidUtf8 => write!(f, "增量段插入文本不是合法 UTF-8"),
            DeltaError::TrailingBytes => write!(f, "增量段记录数与内容不符"),
            DeltaError::TooManyRecords => write!(f, "增量段记录数过多"),
            DeltaError::OffsetOutOfRange {
                offset,
                remove,
                len,
            } => {
                write!(
                    f,
                    "增量段偏移越界：offset={offset} remove={remove} len={len}"
                )
            }
            DeltaError::NotCharBoundary { offset } => {
                write!(f, "增量段偏移不在字符边界：{offset}")
            }
        }
    }
}

impl std::error::Error for DeltaError {}

// ---------- CRC32（IEEE，zlib 多项式 0xEDB88320） ----------

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = crc32_table();

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = CRC32_TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn push_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn read_u16(bytes: &[u8], pos: usize) -> u16 {
    u16::from_le_bytes([bytes[pos], bytes[pos + 1]])
}
fn read_u32(bytes: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
}
fn read_u64(bytes: &[u8], pos: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&bytes[pos..pos + 8]);
    u64::from_le_bytes(a)
}

/// 把一组操作编码成一个段文件。
///
/// 空 `ops` 合法（只有头尾的 20 字节段）；结果超过 [`SEGMENT_MAX_BYTES`] 时返回
/// [`DeltaError::TooLarge`]（写侧自证满足读侧上限）。
pub fn encode_segment(ops: &[DeltaOp]) -> Result<Vec<u8>, DeltaError> {
    let count = u32::try_from(ops.len()).map_err(|_| DeltaError::TooManyRecords)?;
    let mut buf = Vec::with_capacity(HEADER_BYTES + TRAILER_BYTES + ops.len() * 32);
    buf.extend_from_slice(&DELTA_MAGIC);
    push_u16(&mut buf, DELTA_FORMAT_VERSION);
    push_u16(&mut buf, 0);
    for op in ops {
        let start = buf.len();
        push_u64(&mut buf, op.offset);
        push_u64(&mut buf, op.remove);
        push_u64(&mut buf, op.insert.len() as u64);
        buf.extend_from_slice(op.insert.as_bytes());
        let crc = crc32(&buf[start..]);
        push_u32(&mut buf, crc);
    }
    let file_crc = crc32(&buf);
    push_u32(&mut buf, count);
    push_u32(&mut buf, file_crc);
    if buf.len() > SEGMENT_MAX_BYTES {
        return Err(DeltaError::TooLarge {
            len: buf.len(),
            max: SEGMENT_MAX_BYTES,
        });
    }
    Ok(buf)
}

/// 解码一个段文件。任何结构/校验问题都返回错误，不 panic。
pub fn decode_segment(bytes: &[u8]) -> Result<Vec<DeltaOp>, DeltaError> {
    if bytes.len() > SEGMENT_MAX_BYTES {
        return Err(DeltaError::TooLarge {
            len: bytes.len(),
            max: SEGMENT_MAX_BYTES,
        });
    }
    if bytes.len() < HEADER_BYTES + TRAILER_BYTES {
        return Err(DeltaError::Truncated);
    }
    if bytes[..DELTA_MAGIC.len()] != DELTA_MAGIC {
        return Err(DeltaError::BadMagic);
    }
    let version = read_u16(bytes, 8);
    if version != DELTA_FORMAT_VERSION {
        return Err(DeltaError::UnsupportedVersion(version));
    }
    let reserved = read_u16(bytes, 10);
    if reserved != 0 {
        return Err(DeltaError::BadReserved(reserved));
    }
    let body_end = bytes.len() - TRAILER_BYTES;
    let record_count = read_u32(bytes, body_end);
    let file_crc = read_u32(bytes, body_end + 4);
    if crc32(&bytes[..body_end]) != file_crc {
        return Err(DeltaError::BadFileChecksum);
    }
    let max_records = (body_end - HEADER_BYTES) / (RECORD_FIXED_BYTES + RECORD_CRC_BYTES);
    let mut ops = Vec::with_capacity((record_count as usize).min(max_records));
    let mut pos = HEADER_BYTES;
    for _ in 0..record_count {
        if body_end.saturating_sub(pos) < RECORD_FIXED_BYTES + RECORD_CRC_BYTES {
            return Err(DeltaError::Truncated);
        }
        let offset = read_u64(bytes, pos);
        let remove = read_u64(bytes, pos + 8);
        let insert_len = read_u64(bytes, pos + 16);
        let insert_len = usize::try_from(insert_len).map_err(|_| DeltaError::Truncated)?;
        let need = insert_len
            .checked_add(RECORD_CRC_BYTES)
            .ok_or(DeltaError::Truncated)?;
        let insert_start = pos + RECORD_FIXED_BYTES;
        if body_end.saturating_sub(insert_start) < need {
            return Err(DeltaError::Truncated);
        }
        let crc_pos = insert_start + insert_len;
        let stored = read_u32(bytes, crc_pos);
        if crc32(&bytes[pos..crc_pos]) != stored {
            return Err(DeltaError::BadRecordChecksum);
        }
        let insert = std::str::from_utf8(&bytes[insert_start..crc_pos])
            .map_err(|_| DeltaError::InvalidUtf8)?
            .to_owned();
        ops.push(DeltaOp {
            offset,
            remove,
            insert,
        });
        pos = crc_pos + RECORD_CRC_BYTES;
    }
    if pos != body_end {
        return Err(DeltaError::TrailingBytes);
    }
    Ok(ops)
}

// ---------- 文档 diff（单 hunk，前缀/后缀） ----------

fn common_prefix_bytes(a: &[&str], b: &[&str]) -> usize {
    let (mut ia, mut ib) = (0usize, 0usize);
    let (mut oa, mut ob) = (0usize, 0usize);
    let mut total = 0usize;
    while ia < a.len() && ib < b.len() {
        let ab = a[ia].as_bytes();
        let bb = b[ib].as_bytes();
        let sa = &ab[oa..];
        let sb = &bb[ob..];
        let n = sa.len().min(sb.len());
        let common = sa[..n]
            .iter()
            .zip(&sb[..n])
            .take_while(|(x, y)| x == y)
            .count();
        total += common;
        if common < n {
            return total;
        }
        oa += n;
        ob += n;
        if oa == ab.len() {
            ia += 1;
            oa = 0;
        }
        if ob == bb.len() {
            ib += 1;
            ob = 0;
        }
    }
    total
}

fn common_suffix_bytes(a: &[&str], b: &[&str], limit: usize) -> usize {
    let (mut ia, mut ib) = (a.len(), b.len());
    let (mut ra, mut rb) = (0usize, 0usize);
    let mut total = 0usize;
    while total < limit && ia > 0 && ib > 0 {
        let ab = a[ia - 1].as_bytes();
        let bb = b[ib - 1].as_bytes();
        let end_a = ab.len() - ra;
        let end_b = bb.len() - rb;
        if end_a == 0 {
            ia -= 1;
            ra = 0;
            continue;
        }
        if end_b == 0 {
            ib -= 1;
            rb = 0;
            continue;
        }
        let n = end_a.min(end_b).min(limit - total);
        let mut k = 0usize;
        while k < n && ab[end_a - 1 - k] == bb[end_b - 1 - k] {
            k += 1;
        }
        total += k;
        if k < n {
            return total;
        }
        ra += n;
        rb += n;
        if ra == ab.len() {
            ia -= 1;
            ra = 0;
        }
        if rb == bb.len() {
            ib -= 1;
            rb = 0;
        }
    }
    total
}

fn collect_bytes(chunks: &[&str], start: usize, end: usize) -> String {
    let mut out = String::with_capacity(end.saturating_sub(start));
    if start >= end {
        return out;
    }
    let mut pos = 0usize;
    for ch in chunks {
        let len = ch.len();
        let cs = start.saturating_sub(pos);
        let ce = end.min(pos + len).saturating_sub(pos);
        if ce > cs {
            out.push_str(&ch[cs..ce]);
        }
        pos += len;
        if pos >= end {
            break;
        }
    }
    out
}

/// 计算把 `base` 变成 `current` 的单 hunk 增量（最长公共字节前缀 + 最长公共字节后缀）。
///
/// 结果保证：`offset`/`remove` 的边界都落在 `base` 的字符边界上，`insert` 是
/// `current` 的合法切片；把它应用到 `base` 就得到与 `current` 逐字节相同的正文。
/// 两份相同（或一方为空）时也返回合法操作（可能是空操作）。
pub fn diff_documents(base: &Document, current: &Document) -> DeltaOp {
    let a: Vec<&str> = base.chunks().collect();
    let b: Vec<&str> = current.chunks().collect();
    let a_len = base.text_len_bytes();
    let b_len = current.text_len_bytes();
    // 不同码点的 UTF-8 编码可能共享前导字节或尾随续字节；纯字节比较得到的
    // 前缀/后缀因此可能停在码点中间。两者都必须回退到字符边界，否则既会
    // 产出无法通过 apply_delta 校验的偏移，也会让 collect_bytes 在非边界切片。
    let mut prefix = common_prefix_bytes(&a, &b);
    while prefix > 0 && !(base.is_char_boundary(prefix) && current.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let limit = a_len.min(b_len) - prefix;
    let mut suffix = common_suffix_bytes(&a, &b, limit);
    while suffix > 0
        && !(base.is_char_boundary(a_len - suffix) && current.is_char_boundary(b_len - suffix))
    {
        suffix -= 1;
    }
    let insert = collect_bytes(&b, prefix, b_len - suffix);
    DeltaOp {
        offset: prefix as u64,
        remove: (a_len - prefix - suffix) as u64,
        insert,
    }
}

// ---------- 应用 ----------

/// 把单条增量应用到 `doc`。失败时文档原样不动。
pub fn apply_delta(doc: &mut Document, op: &DeltaOp) -> Result<(), DeltaError> {
    let len = doc.text_len_bytes() as u64;
    let end = op
        .offset
        .checked_add(op.remove)
        .ok_or(DeltaError::OffsetOutOfRange {
            offset: op.offset,
            remove: op.remove,
            len,
        })?;
    if end > len {
        return Err(DeltaError::OffsetOutOfRange {
            offset: op.offset,
            remove: op.remove,
            len,
        });
    }
    let start_usize = usize::try_from(op.offset).map_err(|_| DeltaError::OffsetOutOfRange {
        offset: op.offset,
        remove: op.remove,
        len,
    })?;
    let end_usize = usize::try_from(end).map_err(|_| DeltaError::OffsetOutOfRange {
        offset: op.offset,
        remove: op.remove,
        len,
    })?;
    if !doc.is_char_boundary(start_usize) {
        return Err(DeltaError::NotCharBoundary { offset: op.offset });
    }
    if !doc.is_char_boundary(end_usize) {
        return Err(DeltaError::NotCharBoundary { offset: end });
    }
    if !doc.replace_byte_range(start_usize, end_usize, &op.insert) {
        return Err(DeltaError::OffsetOutOfRange {
            offset: op.offset,
            remove: op.remove,
            len,
        });
    }
    Ok(())
}

/// 按顺序应用一组增量。失败时保留此前已成功应用的有效前缀（调用方据此把
/// “base + 有效前缀”作为降级恢复结果）。
pub fn apply_deltas(doc: &mut Document, ops: &[DeltaOp]) -> Result<(), DeltaError> {
    for op in ops {
        apply_delta(doc, op)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn decode_rejects_invalid_utf8_record() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&DELTA_MAGIC);
        push_u16(&mut buf, DELTA_FORMAT_VERSION);
        push_u16(&mut buf, 0);
        let start = buf.len();
        push_u64(&mut buf, 0);
        push_u64(&mut buf, 0);
        push_u64(&mut buf, 1);
        buf.push(0xFF);
        let c = crc32(&buf[start..]);
        push_u32(&mut buf, c);
        let file_crc = crc32(&buf);
        push_u32(&mut buf, 1);
        push_u32(&mut buf, file_crc);
        assert_eq!(decode_segment(&buf), Err(DeltaError::InvalidUtf8));
    }

    #[test]
    fn decode_rejects_trailing_bytes_and_nonzero_reserved() {
        let mut seg = encode_segment(&[DeltaOp {
            offset: 0,
            remove: 0,
            insert: "x".into(),
        }])
        .unwrap();
        let body_end = seg.len() - TRAILER_BYTES;
        seg.insert(body_end, 0);
        let new_body_end = seg.len() - TRAILER_BYTES;
        let crc = crc32(&seg[..new_body_end]);
        let crc_pos = seg.len() - 4;
        seg[crc_pos..].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(decode_segment(&seg), Err(DeltaError::TrailingBytes));

        let mut seg = encode_segment(&[DeltaOp {
            offset: 0,
            remove: 0,
            insert: "x".into(),
        }])
        .unwrap();
        seg[10] = 1;
        assert_eq!(decode_segment(&seg), Err(DeltaError::BadReserved(1)));
    }
}
