//! 原子保存：先写同目录临时文件，再用 rename 原子替换目标文件。
//!
//! 项目从一开始就贯彻的习惯——任何时刻断电或崩溃，目标文件要么是完整的旧内容、
//! 要么是完整的新内容，绝不会出现写了一半的损坏文件。

use std::fs;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, FILE_SHARE_DELETE, FILE_SHARE_READ};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    CreateMutexW, ReleaseMutex, WaitForSingleObject, INFINITE,
};

use crate::document::Document;
use crate::encoding::{ByteOrder, TextEncoding};
use crate::error::CoreError;

/// 落盘缓冲大小（O-15）：与 loader 侧读块 `crate::loader::CHUNK_SIZE` 同口径
/// 的 64 KB。ropey 的存储块只有 KB 级，三条保存路径原本逐块 `write_all`
/// 直写 `File`——50 MB 文档即几十万次 `WriteFile` syscall；经此缓冲后
/// syscall 次数 ≈ 文档字节数 / 64 KB。
const SAVE_BUF_BYTES: usize = 64 * 1024;

/// 目标文件在某一时刻的外部修改比对戳：`(mtime, size)`。
pub type FileStamp = (SystemTime, u64);

/// 写盘方在真正替换目标之前要复核的文件状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedStamp {
    /// 兼容旧调用：不做复核。
    Unchecked,
    /// 开始时目标不存在；提交时仍须不存在。
    Absent,
    /// 开始时目标的 `(mtime, size)`；提交时必须一模一样。
    Exact(FileStamp),
}

/// 取目标文件的当前比对戳；元数据或 mtime 不可得时返回 `None`。
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?;
    Some((mtime, meta.len()))
}

impl ExpectedStamp {
    /// 提交前复核。`Absent` 只把明确的 NotFound 当“仍不存在”，权限等
    /// 未知状态按冲突处理；宁可拒写，也不冒覆盖未知目标的风险。
    fn matches(self, path: &Path) -> bool {
        match self {
            ExpectedStamp::Unchecked => true,
            ExpectedStamp::Absent => matches!(
                fs::metadata(path),
                Err(error) if error.kind() == io::ErrorKind::NotFound
            ),
            ExpectedStamp::Exact(expected) => file_stamp(path) == Some(expected),
        }
    }
}

/// 原子写内部的提交失败：I/O 失败或竞争复核失败。
#[derive(Debug)]
enum CommitError {
    Io(io::Error),
    StampChanged,
}

fn commit_error(path: &Path, error: CommitError) -> CoreError {
    match error {
        CommitError::Io(source) => CoreError::Write {
            path: path.to_path_buf(),
            source,
        },
        CommitError::StampChanged => CoreError::ChangedOnDisk {
            path: path.to_path_buf(),
        },
    }
}

/// 同一个目标文件在本进程/其他 Editpad 实例中的提交串行化。
///
/// 命名互斥体活在 Local 会话命名空间，进程崩溃由系统自动释放；它只让遵守
/// 同一协议的 Editpad 写者排队。非 Windows 平台暂时退化为无锁。
#[cfg(windows)]
struct SaveCommitLock {
    handle: usize,
}

#[cfg(windows)]
impl SaveCommitLock {
    fn acquire(path: &Path) -> io::Result<Self> {
        let key = crate::paths::normalized_path_key(path);
        let name = format!(
            "Local\\Editpad-Save-{:016x}",
            crate::paths::fnv1a64(key.as_bytes())
        );
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let wait = WaitForSingleObject(handle, INFINITE);
            if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
                let error = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(error);
            }
            Ok(Self {
                handle: handle as usize,
            })
        }
    }
}

#[cfg(windows)]
impl Drop for SaveCommitLock {
    fn drop(&mut self) {
        let handle = self.handle as HANDLE;
        unsafe {
            let _ = ReleaseMutex(handle);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
struct SaveCommitLock;

#[cfg(not(windows))]
impl SaveCommitLock {
    fn acquire(_path: &Path) -> io::Result<Self> {
        Ok(Self)
    }
}

/// 复核与替换期间阻止新的普通写打开目标文件。
///
/// 共享模式允许读和删除，因此本函数自己的 rename 能替换目标；其他持写句柄
/// 的程序会让这里的 open 失败，从而按外部修改冲突拒写。非协作的原子替换
/// 不经过这个句柄，窗口仍无法由普通文件 API 完全消除。
#[cfg(windows)]
fn hold_target_writer(path: &Path) -> io::Result<Option<fs::File>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)?;
    Ok(Some(file))
}

#[cfg(not(windows))]
fn hold_target_writer(_path: &Path) -> io::Result<Option<fs::File>> {
    Ok(None)
}

/// `Absent` 目标用“目标已存在就失败”的移动，补上“检查后到 rename 前别人
/// 新建了同名文件”的窗口。其他情况仍是原子替换。
#[cfg(windows)]
fn move_new_only(source: &Path, target: &Path) -> io::Result<()> {
    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        let raw: Vec<u16> = absolute.as_os_str().encode_wide().collect();
        let mut out = Vec::with_capacity(raw.len() + 8);
        if raw.len() >= 240 {
            if raw.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]) {
                out.extend(raw);
            } else if raw.starts_with(&[b'\\' as u16, b'\\' as u16]) {
                out.extend("\\\\?\\UNC\\".encode_utf16());
                out.extend(&raw[2..]);
            } else {
                out.extend("\\\\?\\".encode_utf16());
                out.extend(raw);
            }
        } else {
            out.extend(raw);
        }
        out.push(0);
        Ok(out)
    }
    let from = wide(source)?;
    let to = wide(target)?;
    let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn commit_rename(source: &Path, target: &Path, expected: ExpectedStamp) -> Result<(), CommitError> {
    #[cfg(windows)]
    if matches!(expected, ExpectedStamp::Absent) {
        return match move_new_only(source, target) {
            Ok(()) => Ok(()),
            Err(error) => {
                if fs::symlink_metadata(target).is_ok() {
                    Err(CommitError::StampChanged)
                } else {
                    Err(CommitError::Io(error))
                }
            }
        };
    }
    fs::rename(source, target).map_err(CommitError::Io)
}

// 测试钩子（O-15 flush 时序契约）：原子写各步骤的**执行顺序**。
//
// 「缓冲必须在 rename 之前 flush」是数据损毁级的时序命题，但在返回值与
// 落盘结果上都不可观测——BufWriter 的 Drop 会在函数返回后补一次写，目标
// 文件照样完整，只有「flush 之前进程没了」这种真实掉电场景才暴露；耗时
// 断言在本仓库不被接受（假红假绿）。故记步骤序列，与 app 层
// `EditorCore::line_text_calls` 同形状，生产构建整块不参与编译。
#[cfg(test)]
thread_local! {
    static WRITE_STEPS: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// 测试用：在 sync 之后、竞争复核之前改写目标，确定性模拟外部修改。
    static BEFORE_COMMIT_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
    /// 测试用：在复核通过之后、真正替换之前制造竞争。
    static AFTER_CHECK_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

#[cfg(test)]
fn write_steps() -> Vec<&'static str> {
    WRITE_STEPS.with(|s| s.borrow().clone())
}

#[cfg(test)]
fn set_before_commit_hook(hook: impl FnOnce() + 'static) {
    BEFORE_COMMIT_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
fn set_after_check_hook(hook: impl FnOnce() + 'static) {
    AFTER_CHECK_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
fn clear_write_steps() {
    WRITE_STEPS.with(|s| s.borrow_mut().clear());
}

pub fn save_atomic(path: &Path, contents: &str) -> Result<(), CoreError> {
    write_atomic(path, contents.as_bytes()).map_err(|source| CoreError::Write {
        path: path.to_path_buf(),
        source,
    })
}

/// 保存目标编码（P67）：v1 三种，覆盖中文 Windows 的常见需求
/// （与老工具交换 GBK 文件、需要 BOM 的消费方）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveEncoding {
    /// UTF-8 无 BOM（默认；历史行为）。
    Utf8,
    /// UTF-8 带 BOM（EF BB BF 前缀）。
    Utf8Bom,
    /// GBK。无法映射的字符（如 emoji）按 WHATWG 规则以 `&#N;` 数值
    /// 实体写入，[`EncodeNotice::unmappable`] 置位供 UI 告知。
    Gbk,
    // ---------- P127：CJK 传统编码扩展（encoding_rs 全部内置） ----------
    /// Big5（繁体中文）。
    Big5,
    /// Shift_JIS（日文）。
    ShiftJis,
    /// EUC-JP（日文）。
    EucJp,
    /// EUC-KR（韩文）。
    EucKr,
    // ---------- M1/E1：UTF-16 宽编码写入目标 ----------
    /// UTF-16LE，写盘时带 BOM（FF FE）。
    Utf16Le,
    /// UTF-16BE，写盘时带 BOM（FE FF）。
    Utf16Be,
}

impl SaveEncoding {
    /// 全部可选编码目标（P260 + M1/E2）：旧七种 + UTF-16LE/BE（写盘带
    /// BOM）。`label` 反查、会话清单编解码与「编码弹层条目是否覆盖全集」
    /// 的对拍都从这里取。
    pub const ALL: [SaveEncoding; 9] = [
        SaveEncoding::Utf8,
        SaveEncoding::Utf8Bom,
        SaveEncoding::Gbk,
        SaveEncoding::Big5,
        SaveEncoding::ShiftJis,
        SaveEncoding::EucJp,
        SaveEncoding::EucKr,
        SaveEncoding::Utf16Le,
        SaveEncoding::Utf16Be,
    ];

    /// 与 [`Self::ALL`] 同值的显式目标全集别名（E1 过渡名保留）。
    pub const ALL_TARGETS: [SaveEncoding; 9] = Self::ALL;

    /// 九种标签的精确反查（[`Self::ALL`] 的逆）。未知标签返回 `None`——
    /// 会话清单里的编码名可能来自旧版本或手改过的文件，降级成"没有偏好"
    /// 比让整份清单解析失败要好。
    pub fn from_label(label: &str) -> Option<SaveEncoding> {
        Self::ALL.into_iter().find(|e| e.label() == label)
    }

    /// 状态栏/提示用的规范标签（与 loader 嗅探标签同口径）。
    pub fn label(&self) -> &'static str {
        match self {
            SaveEncoding::Utf8 => "UTF-8",
            SaveEncoding::Utf8Bom => "UTF-8(BOM)",
            SaveEncoding::Gbk => "GBK",
            SaveEncoding::Big5 => "Big5",
            SaveEncoding::ShiftJis => "Shift_JIS",
            SaveEncoding::EucJp => "EUC-JP",
            SaveEncoding::EucKr => "EUC-KR",
            SaveEncoding::Utf16Le => "UTF-16LE",
            SaveEncoding::Utf16Be => "UTF-16BE",
        }
    }

    /// 把旧的保存菜单/会话偏好枚举映射成共享编码模型。UTF-16 目标写盘带
    /// BOM（与 [`TextEncoding::UTF16LE`]/[`TextEncoding::UTF16BE`] 一致）。
    pub const fn text_encoding(self) -> TextEncoding {
        match self {
            SaveEncoding::Utf8 => TextEncoding::UTF8,
            SaveEncoding::Utf8Bom => TextEncoding::UTF8_BOM,
            SaveEncoding::Gbk => TextEncoding::Gbk,
            SaveEncoding::Big5 => TextEncoding::Big5,
            SaveEncoding::ShiftJis => TextEncoding::ShiftJis,
            SaveEncoding::EucJp => TextEncoding::EucJp,
            SaveEncoding::EucKr => TextEncoding::EucKr,
            SaveEncoding::Utf16Le => TextEncoding::UTF16LE,
            SaveEncoding::Utf16Be => TextEncoding::UTF16BE,
        }
    }
}

impl From<SaveEncoding> for TextEncoding {
    fn from(value: SaveEncoding) -> Self {
        value.text_encoding()
    }
}

/// 一次编码落盘的附带信息（P67）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EncodeNotice {
    /// 存在无法用目标编码表示的字符（已按 `&#N;` 数值实体写入）。
    pub unmappable: bool,
}

/// 按指定编码落盘文档（P67）：UTF-8 走原 [`save_document_atomic`] 快路径；
/// BOM 变体先写前缀再原样分块；GBK 用 encoding_rs 编码器流式转换——
/// rope 块不劈字符（ropey 保证），逐块喂给有状态编码器，全程不产生
/// 整文档编码副本。原子性（临时文件 + rename + sync）与 `write_atomic_with`
/// 完全一致。
pub fn save_document_encoded(
    path: &Path,
    doc: &Document,
    encoding: SaveEncoding,
) -> Result<EncodeNotice, CoreError> {
    save_document_with_encoding(path, doc, encoding.text_encoding())
}

/// 按共享编码模型落盘（M1/E1）：UTF-8 走原有分块快路径；UTF-16LE/BE 按
/// rope 块写 UTF-16 码元（代理对由 `str::encode_utf16` 完整产出），BOM 是否
/// 写入由模型的 `bom` 事实决定；传统 CJK 编码仍走有状态编码器。所有分支
/// 都经过 `write_atomic_with` 的临时文件 + flush + sync + rename。
pub fn save_document_with_encoding(
    path: &Path,
    doc: &Document,
    encoding: TextEncoding,
) -> Result<EncodeNotice, CoreError> {
    save_document_with_encoding_checked(path, doc, encoding, ExpectedStamp::Unchecked)
}

/// 与 [`save_document_with_encoding`] 相同，但在临时文件已 flush、sync 后、
/// `rename` 之前复核 `expected`。若磁盘已被其他程序改动，返回
/// [`CoreError::ChangedOnDisk`] 并删除临时文件，目标文件保持外部版本不动。
///
/// 复核与 `rename` 之间仍存在操作系统层面的极窄窗口；本函数提供的是
/// “保存启动后到提交点之间的外部修改不覆盖”，不是跨进程文件锁。
pub fn save_document_with_encoding_checked(
    path: &Path,
    doc: &Document,
    encoding: TextEncoding,
    expected: ExpectedStamp,
) -> Result<EncodeNotice, CoreError> {
    match encoding {
        TextEncoding::Utf8 { bom: false } => {
            save_document_atomic_checked(path, doc, expected).map(|_| EncodeNotice::default())
        }
        TextEncoding::Utf8 { bom: true } => write_atomic_checked(path, expected, |file| {
            if let Some(bom) = encoding.bom_bytes() {
                file.write_all(bom)?;
            }
            for chunk in doc.chunks() {
                file.write_all(chunk.as_bytes())?;
            }
            Ok(())
        })
        .map(|_| EncodeNotice::default())
        .map_err(|error| commit_error(path, error)),
        TextEncoding::Utf16Le { .. } | TextEncoding::Utf16Be { .. } => {
            save_with_utf16(path, doc, encoding, expected)
        }
        TextEncoding::Gbk => save_with_legacy_encoder(path, doc, encoding_rs::GBK, expected),
        TextEncoding::Big5 => save_with_legacy_encoder(path, doc, encoding_rs::BIG5, expected),
        TextEncoding::ShiftJis => {
            save_with_legacy_encoder(path, doc, encoding_rs::SHIFT_JIS, expected)
        }
        TextEncoding::EucJp => save_with_legacy_encoder(path, doc, encoding_rs::EUC_JP, expected),
        TextEncoding::EucKr => save_with_legacy_encoder(path, doc, encoding_rs::EUC_KR, expected),
    }
}

/// UTF-16 分块写盘：每个 rope 块只编码成一份该块的 UTF-16 码元字节，
/// 经 BufWriter 落盘，不构造全文编码副本。块边界由 ropey 保证落在字符
/// 边界上，所以代理对（emoji 等补充平面字符）不会跨块劈开；`encode_utf16`
/// 逐码元大小为 2 字节，LE/BE 由模型显式字节序决定。
fn save_with_utf16(
    path: &Path,
    doc: &Document,
    encoding: TextEncoding,
    expected: ExpectedStamp,
) -> Result<EncodeNotice, CoreError> {
    let order = encoding.byte_order().expect("UTF-16 目标必须有字节序");
    let io = write_atomic_checked(path, expected, |file| {
        if let Some(bom) = encoding.bom_bytes() {
            file.write_all(bom)?;
        }
        let mut buf: Vec<u8> = Vec::new();
        for chunk in doc.chunks() {
            buf.clear();
            buf.reserve(chunk.len() * 2);
            for unit in chunk.encode_utf16() {
                match order {
                    ByteOrder::Little => buf.extend_from_slice(&unit.to_le_bytes()),
                    ByteOrder::Big => buf.extend_from_slice(&unit.to_be_bytes()),
                }
            }
            file.write_all(&buf)?;
        }
        Ok(())
    });
    io.map(|_| EncodeNotice::default())
        .map_err(|error| commit_error(path, error))
}

/// P127：CJK 传统编码的通用落盘路径（GBK 原实现泛化）：有状态编码器
/// 逐 rope 块流式转换，无法映射字符按数值实体写入（encoding_rs
/// encode 语义），原子性与 [`write_atomic_with`] 一致。GBK/Big5/
/// Shift_JIS/EUC 系均为无跨块状态编码器，分块喂入安全。
fn save_with_legacy_encoder(
    path: &Path,
    doc: &Document,
    enc: &'static encoding_rs::Encoding,
    expected: ExpectedStamp,
) -> Result<EncodeNotice, CoreError> {
    let mut encoder = enc.new_encoder();
    let mut buf: Vec<u8> = Vec::new();
    let mut unmappable = false;
    let io = write_atomic_checked(path, expected, |file| {
        for chunk in doc.chunks() {
            feed_encoder(&mut encoder, chunk, false, &mut buf, file, &mut unmappable)?;
        }
        // 收尾：last=true 让编码器冲刷内部状态
        feed_encoder(&mut encoder, "", true, &mut buf, file, &mut unmappable)
    });
    io.map(|_| EncodeNotice { unmappable })
        .map_err(|error| commit_error(path, error))
}

/// 把 `src` 喂给编码器直到全部消费，产出的字节即时经 `file` 落盘。
///
/// ⚠️ `encode_from_utf8_to_vec` 只写 `dst` 的**现有富余容量**（它把 `len`
/// 临时抬到 `capacity`、按实际写入长度还原，全程不 realloc），容量不足时
/// 返回 `OutputFull` 且**只消费前 `read` 个输入字节**。因此必须按 `read`
/// 前进游标、续喂剩余输入——丢弃返回值会让块尾静默蒸发。预留系数也不能
/// 按「GBK ≤2 字节/字符」估：不可映射字符走 HTML 十进制实体，2 字节字符
/// （希伯来/阿拉伯/亚美尼亚等）的 `&#NNNN;` 是 7 字节 = **3.5×输入字节**，
/// ×3 的预留在输入 >32 字节时必然溢出。×4 + 16 可让绝大多数块一次通过。
fn feed_encoder(
    encoder: &mut encoding_rs::Encoder,
    src: &str,
    last: bool,
    buf: &mut Vec<u8>,
    file: &mut std::io::BufWriter<fs::File>,
    unmappable: &mut bool,
) -> std::io::Result<()> {
    let mut rest = src;
    loop {
        buf.reserve(rest.len() * 4 + 16);
        let (result, read, had_errors) = encoder.encode_from_utf8_to_vec(rest, buf, last);
        *unmappable |= had_errors;
        file.write_all(buf)?;
        buf.clear();
        // `read` 恒落在字符边界上（编码器不会劈开多字节序列）
        rest = &rest[read..];
        if matches!(result, encoding_rs::CoderResult::InputEmpty) {
            return Ok(());
        }
        if read == 0 {
            // 一个输入单元都写不下（预留已覆盖 10 字节实体上界，正常到不了）：
            // 强制扩容续喂，避免原地打转
            buf.reserve(buf.capacity() + 64);
        }
    }
}

/// 文档原子保存（P19 行动项 3）：按 rope 存储块逐块写临时文件，
/// 全程不产生全文 String——50MB 文档的保存峰值从「rope + 全文拷贝」
/// 降回「只有 rope」。字节产物与 [`save_atomic`](`save_atomic`)
/// 写 `doc.to_text()` 完全一致。
pub fn save_document_atomic(path: &Path, doc: &Document) -> Result<(), CoreError> {
    save_document_atomic_checked(path, doc, ExpectedStamp::Unchecked)
}

fn save_document_atomic_checked(
    path: &Path,
    doc: &Document,
    expected: ExpectedStamp,
) -> Result<(), CoreError> {
    write_atomic_checked(path, expected, |file| {
        for chunk in doc.chunks() {
            file.write_all(chunk.as_bytes())?;
        }
        Ok(())
    })
    .map_err(|error| commit_error(path, error))
}

/// 原子写核心：先写同目录临时文件再 rename 替换。
/// 返回原生 [`std::io::Error`] 供 crate 内复用（如设置层保持原有签名）。
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_with(path, |file| file.write_all(bytes))
}

/// 原子写的内容生产端抽象：调用方拿到已创建的**带缓冲**临时文件写入器，
/// 自行决定一次性写还是分块写；flush、sync 与 rename 由本函数统一收口。
///
/// ⚠️ 闭包**不需要**自己 flush（也 flush 不掉什么）：本函数在闭包返回后
/// 显式 `flush()` 并把其结果向上报错，随后才 `sync_all()` + rename。
/// 顺序若写成「先 rename 后 flush」或忽略 flush 的错误，掉电/崩溃后目标
/// 文件会是空文件或半截文件——数据损毁级回归，比性能问题严重得多。
fn write_atomic_with<F>(path: &Path, produce: F) -> std::io::Result<()>
where
    F: FnOnce(&mut std::io::BufWriter<fs::File>) -> std::io::Result<()>,
{
    write_atomic_checked(path, ExpectedStamp::Unchecked, produce).map_err(|error| match error {
        CommitError::Io(source) => source,
        // Unchecked 不做复核，带戳错误不可能从这一支产生。
        CommitError::StampChanged => io::Error::other("unchecked atomic write reported a conflict"),
    })
}

/// 带提交点复核的原子写：produce → flush → sync →（测试注入）→ 复核
/// → rename。复核不通过时删除临时文件并返回 [`CommitError::StampChanged`]。
fn write_atomic_checked<F>(
    path: &Path,
    expected: ExpectedStamp,
    produce: F,
) -> Result<(), CommitError>
where
    F: FnOnce(&mut std::io::BufWriter<fs::File>) -> std::io::Result<()>,
{
    let tmp_path = temp_sibling(path);

    // 临时文件与目标同目录 → 同一卷上，rename 才能原子完成
    let result = (|| -> std::io::Result<()> {
        let file = fs::File::create(&tmp_path)?;
        let mut writer = io::BufWriter::with_capacity(SAVE_BUF_BYTES, file);
        produce(&mut writer)?;
        #[cfg(test)]
        WRITE_STEPS.with(|s| s.borrow_mut().push("produce"));
        // 缓冲里剩的字节必须先落到文件，再 sync、再 rename
        writer.flush()?;
        #[cfg(test)]
        WRITE_STEPS.with(|s| s.borrow_mut().push("flush"));
        // flush 之后缓冲已空，经 get_mut 拿回句柄做 sync_all
        // （不用 into_inner：其失败会把缓冲连同句柄一起吞掉，这里无状态可丢）
        let file = writer.get_mut();
        // sync 完成后再 rename，防掉电丢内容
        file.sync_all()?;
        #[cfg(test)]
        WRITE_STEPS.with(|s| s.borrow_mut().push("sync"));
        Ok(())
    })();
    if let Err(source) = result {
        let _ = fs::remove_file(&tmp_path); // 失败时清理现场
        return Err(CommitError::Io(source));
    }

    #[cfg(test)]
    BEFORE_COMMIT_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });

    // 临时文件已经完整并 sync。先进入同目标的 Editpad 提交临界区，再复核并替换：
    // 命名互斥体让多份 Editpad 的「检查 → 替换」不再互相穿插。
    let _commit_lock = if matches!(expected, ExpectedStamp::Unchecked) {
        None
    } else {
        match SaveCommitLock::acquire(path) {
            Ok(lock) => Some(lock),
            Err(source) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(CommitError::Io(source));
            }
        }
    };
    // 目标已在时，只要外部程序还持写打开，这里的 open 就会失败；通过后到
    // 替换前，新的普通写打开也会被共享模式挡住。
    let _writer_guard = if matches!(expected, ExpectedStamp::Exact(_)) {
        match hold_target_writer(path) {
            Ok(guard) => guard,
            Err(_) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(CommitError::StampChanged);
            }
        }
    } else {
        None
    };

    // 此刻再看目标，外部改动才不会被 rename 盖掉。
    if !matches!(expected, ExpectedStamp::Unchecked) {
        #[cfg(test)]
        WRITE_STEPS.with(|s| s.borrow_mut().push("check"));
        if !expected.matches(path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(CommitError::StampChanged);
        }
    }

    #[cfg(test)]
    AFTER_CHECK_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });

    if let Err(error) = commit_rename(&tmp_path, path, expected) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    #[cfg(test)]
    WRITE_STEPS.with(|s| s.borrow_mut().push("rename"));

    Ok(())
}

/// 目标同目录下的兄弟临时文件名：
/// `note.txt` → `note.txt.<pid>.<seq>.editpad-tmp`
///
/// P146：曾恒为 `note.txt.editpad-tmp`——手动保存与自动保存（或连按
/// Ctrl+S）并发时，两个写者对同一临时文件各自 create（截断）+分块写
/// +rename，大文件写入窗口内交错会把目标文件写坏。pid + 进程内单调
/// 序号让每个写者独占自己的临时文件：rename 原子性保证目标最终是
/// 「某一次完整写入」，绝不交错损坏。
fn temp_sibling(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let suffix = format!(".{}.{}.editpad-tmp", std::process::id(), seq);
    // 目标名合法不等于「目标名 + 后缀」合法：NTFS 的单个路径分量上限是
    // 255 个 UTF-16 单元（多数 Unix 文件系统是 255 字节）。文件名贴着上限
    // 时，派生出的临时名会以 ERROR_FILENAME_EXCED_RANGE 失败，而目标路径
    // 本身其实可写——保存因此平白失败。放不下就换短基名：临时文件只活到
    // rename 为止，可读性不重要，唯一性由 pid + 进程内序号保证。
    const MAX_COMPONENT_BYTES: usize = 240;
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    if name.len() + suffix.len() > MAX_COMPONENT_BYTES {
        name.clear();
    }
    name.push(suffix);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        // 统一落盘入口：工作区根 target/test-scratch（cargo clean 可回收）
        crate::test_scratch::dir(&format!("saver-{tag}"))
    }

    /// P260 + M1/E2：九种 `SaveEncoding` 的 `from_label` 是 `label` 的
    /// **exact 逆**；全部目标都与共享 `TextEncoding` 模型一一对应且标签唯一。
    ///
    /// 会话清单存的是标签字符串（编解码跨版本稳），恢复时靠这个反查把
    /// `"GBK"` 变回 `SaveEncoding::Gbk`。若两个函数各写一份、或两个编码共用
    /// 一个标签，反查就会静默取错编码——所以全集遍历 + 唯一性一起钉。
    #[test]
    fn save_encoding_labels_roundtrip_and_targets_cover_the_model() {
        assert_eq!(SaveEncoding::ALL.len(), 9, "编码全集条目数");
        assert_eq!(SaveEncoding::ALL_TARGETS.len(), 9, "可落盘目标九种");
        let mut labels: Vec<&str> = Vec::new();
        for e in SaveEncoding::ALL {
            let l = e.label();
            assert_eq!(
                SaveEncoding::from_label(l),
                Some(e),
                "标签 {l:?} 反查不回 {e:?}——会话清单恢复会静默取错编码"
            );
            assert!(
                !labels.contains(&l),
                "标签 {l:?} 重复，反查会取到另一个编码"
            );
            labels.push(l);
        }
        for e in SaveEncoding::ALL_TARGETS {
            let model = e.text_encoding();
            assert!(
                TextEncoding::ALL.contains(&model),
                "{e:?} 映射出的模型必须属于共享编码全集"
            );
            assert_eq!(
                TextEncoding::from_label(model.label()),
                Some(model),
                "{e:?} 的显示标签必须能反查共享模型"
            );
        }
        // 未知/损坏的标签降级成 None（不是 panic、也不是悄悄退回 UTF-8）
        for bad in ["", "utf-8", "UTF8", "UTF-7", "gbk", "GB2312", "未知编码"] {
            assert_eq!(SaveEncoding::from_label(bad), None, "{bad:?} 不该被认出来");
        }
        // M1/E2：UTF-16LE/BE 标签现在必须能反查到对应保存目标。
        assert_eq!(
            SaveEncoding::from_label("UTF-16LE"),
            Some(SaveEncoding::Utf16Le)
        );
        assert_eq!(
            SaveEncoding::from_label("UTF-16BE"),
            Some(SaveEncoding::Utf16Be)
        );
    }

    #[test]
    fn save_roundtrip_and_overwrite_leaves_no_tmp() {
        let dir = scratch_dir("atomic");
        let target = dir.join("note.txt");

        save_atomic(&target, "第一版").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "第一版");

        save_atomic(&target, "第二版").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "第二版");

        assert!(
            !temp_sibling(&target).exists(),
            "临时文件必须被 rename 消费掉"
        );

        fs::remove_dir_all(&dir).ok();
    }

    /// 九种编码都必须经过同一个提交点复核：开始时目标存在，写盘途中
    /// 被外部改动时不得 rename 覆盖，返回 ChangedOnDisk 并清理临时文件。
    #[test]
    fn checked_save_rejects_external_change_for_every_encoding() {
        let dir = scratch_dir("checked-conflict");
        let doc = Document::from_str("编辑器里的内容\nsecond line");
        for (i, enc) in SaveEncoding::ALL_TARGETS.iter().enumerate() {
            let target = dir.join(format!("conflict-{i}.txt"));
            fs::write(&target, b"opened version").unwrap();
            let expected = ExpectedStamp::Exact(file_stamp(&target).unwrap());
            let external = format!("external version {i}").into_bytes();
            let external_for_hook = external.clone();
            let target_for_hook = target.clone();
            set_before_commit_hook(move || {
                fs::write(&target_for_hook, &external_for_hook).unwrap();
            });
            let result =
                save_document_with_encoding_checked(&target, &doc, enc.text_encoding(), expected);
            assert!(
                matches!(result, Err(CoreError::ChangedOnDisk { .. })),
                "{enc:?} 必须报告 ChangedOnDisk，实际 {result:?}"
            );
            assert_eq!(
                fs::read(&target).unwrap(),
                external,
                "{enc:?} 不得覆盖外部版本"
            );
            let leftovers: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with(&format!("conflict-{i}.txt"))
                        && e.file_name().to_string_lossy().ends_with(".editpad-tmp")
                })
                .collect();
            assert!(
                leftovers.is_empty(),
                "{enc:?} 冲突后不得留下临时文件: {leftovers:?}"
            );
        }
        fs::remove_dir_all(&dir).ok();
    }

    /// 九种编码的复核成功路径保持原行为：目标按预期戳未变时正常替换。
    #[test]
    fn checked_save_succeeds_for_every_encoding_when_stamp_matches() {
        let dir = scratch_dir("checked-success");
        let doc = Document::from_str("新内容\nline two");
        for (i, enc) in SaveEncoding::ALL_TARGETS.iter().enumerate() {
            let target = dir.join(format!("success-{i}.txt"));
            fs::write(&target, b"old version").unwrap();
            let expected = ExpectedStamp::Exact(file_stamp(&target).unwrap());
            let result =
                save_document_with_encoding_checked(&target, &doc, enc.text_encoding(), expected);
            assert!(result.is_ok(), "{enc:?} 复核通过时应保存成功：{result:?}");
            assert_ne!(
                fs::read(&target).unwrap(),
                b"old version",
                "{enc:?} 应写入新内容"
            );
        }
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".editpad-tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "成功保存后不得留下临时文件: {leftovers:?}"
        );
        fs::remove_dir_all(&dir).ok();
    }

    /// `Absent` 只接受目标仍不存在；新建后被别人先写出时必须拒写。
    /// `check` 步骤位于 sync 之后、rename 之前，冲突路径不会走到 rename。
    #[test]
    fn checked_save_absent_and_commit_order() {
        let dir = scratch_dir("checked-absent");
        let doc = Document::from_str("local");
        let fresh = dir.join("fresh.txt");
        save_document_with_encoding_checked(
            &fresh,
            &doc,
            TextEncoding::UTF8,
            ExpectedStamp::Absent,
        )
        .expect("目标开始时不存在，应允许新建");
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "local");

        let raced = dir.join("raced.txt");
        set_before_commit_hook({
            let raced = raced.clone();
            move || fs::write(&raced, b"someone else").unwrap()
        });
        clear_write_steps();
        let result = save_document_with_encoding_checked(
            &raced,
            &doc,
            TextEncoding::UTF8,
            ExpectedStamp::Absent,
        );
        assert!(matches!(result, Err(CoreError::ChangedOnDisk { .. })));
        assert_eq!(fs::read_to_string(&raced).unwrap(), "someone else");
        assert_eq!(
            write_steps(),
            vec!["produce", "flush", "sync", "check"],
            "复核必须发生在 sync 之后、rename 之前"
        );
        fs::remove_dir_all(&dir).ok();
    }

    /// 两个 Editpad 写者对同一目标时，后到者必须等前一个提交区释放。
    #[test]
    #[cfg(windows)]
    fn save_commit_mutex_serializes_same_target() {
        let dir = scratch_dir("save-lock-mutex");
        let target = dir.join("shared.txt");
        let first = SaveCommitLock::acquire(&target).expect("首个提交锁应成功");
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let waited = target.clone();
        let thread = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let _guard = SaveCommitLock::acquire(&waited).expect("释放后应能获得提交锁");
            done_tx.send(()).unwrap();
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("写者线程应已启动");
        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(150))
                .is_err(),
            "同名目标的后到写者必须被互斥体挡住"
        );
        drop(first);
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("前一个提交释放后，后到写者应继续");
        thread.join().unwrap();
        fs::remove_dir_all(&dir).ok();
    }

    /// 真实双进程：另一个测试进程持有同一目标的提交锁时，本进程必须等待。
    /// 同进程线程测试析构共享内核对象的方式过于温和，这里重新走一遍
    /// CreateMutex/命名空间查找，确认系统级互斥体确实跨进程生效。
    #[test]
    #[cfg(windows)]
    fn save_commit_mutex_serializes_across_processes() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let dir = scratch_dir("save-lock-process");
        let target = dir.join("shared.txt");
        let ready = dir.join("child-ready");
        let release = dir.join("parent-release");

        let exe = std::env::current_exe().expect("应能取得当前测试可执行文件");
        let mut child = Command::new(&exe)
            .args([
                "--exact",
                "saver::tests::save_lock_child_helper",
                "--nocapture",
            ])
            .env("EDITPAD_LOCK_CHILD_TARGET", &target)
            .env("EDITPAD_LOCK_CHILD_READY", &ready)
            .env("EDITPAD_LOCK_CHILD_RELEASE", &release)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("应能启动持有提交锁的子进程");

        let ready_deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            if let Some(status) = child.try_wait().expect("查询锁子进程状态失败") {
                panic!("锁子进程提前退出：{status:?}");
            }
            assert!(Instant::now() < ready_deadline, "等待子进程取得提交锁超时");
            std::thread::sleep(Duration::from_millis(20));
        }

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let waited = target.clone();
        let waiter = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let _guard = SaveCommitLock::acquire(&waited).expect("释放后父进程应能取得提交锁");
            done_tx.send(()).unwrap();
        });
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("父进程的等待线程应已启动");
        assert!(
            done_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "子进程仍持有提交锁时，父进程不得进入提交区"
        );

        fs::write(&release, b"release").expect("应能写入放行标记");
        done_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("子进程退出提交区后，父进程应继续");
        let status = child.wait().expect("应能等待锁子进程退出");
        assert!(status.success(), "锁子进程应正常退出：{status:?}");
        waiter.join().expect("应能等待父进程锁线程结束");
        fs::remove_dir_all(&dir).ok();
    }

    /// 跨进程测试的子进程入口；不带环境变量时是普通空测试，不干扰常规套件。
    #[test]
    #[cfg(windows)]
    fn save_lock_child_helper() {
        use std::time::{Duration, Instant};

        let Ok(target) = std::env::var("EDITPAD_LOCK_CHILD_TARGET") else {
            return;
        };
        let ready = PathBuf::from(
            std::env::var("EDITPAD_LOCK_CHILD_READY").expect("缺少子进程 ready 路径"),
        );
        let release = PathBuf::from(
            std::env::var("EDITPAD_LOCK_CHILD_RELEASE").expect("缺少子进程 release 路径"),
        );
        let _guard = SaveCommitLock::acquire(Path::new(&target)).expect("子进程应能取得提交锁");
        fs::write(&ready, b"ready").expect("子进程应能写入 ready 标记");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !release.exists() {
            assert!(
                Instant::now() < deadline,
                "等待父进程放行标记超时，子进程将退出以释放锁"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// 目标被普通写句柄占用时，复核点必须拒写而不是覆盖。
    #[test]
    #[cfg(windows)]
    fn checked_save_refuses_target_held_open_for_write() {
        let dir = scratch_dir("save-lock-writer");
        let target = dir.join("busy.txt");
        fs::write(&target, b"old").unwrap();
        let expected = ExpectedStamp::Exact(file_stamp(&target).unwrap());
        let writer = fs::OpenOptions::new().write(true).open(&target).unwrap();
        let doc = Document::from_str("new");
        let result =
            save_document_with_encoding_checked(&target, &doc, TextEncoding::UTF8, expected);
        assert!(matches!(result, Err(CoreError::ChangedOnDisk { .. })));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        drop(writer);
        fs::remove_dir_all(&dir).ok();
    }

    /// `Absent` 目标在复核通过后被别人新建：不替换的新建移动必须失败，
    /// 对方文件保持原样。这是旧 `fs::rename` 在 Windows 上会覆盖的窗口。
    #[test]
    #[cfg(windows)]
    fn checked_save_absent_refuses_target_created_after_check() {
        let dir = scratch_dir("save-lock-absent-race");
        let target = dir.join("raced.txt");
        clear_write_steps();
        set_after_check_hook({
            let target = target.clone();
            move || fs::write(&target, b"created after check").unwrap()
        });
        let doc = Document::from_str("ours");
        let result = save_document_with_encoding_checked(
            &target,
            &doc,
            TextEncoding::UTF8,
            ExpectedStamp::Absent,
        );
        assert!(matches!(result, Err(CoreError::ChangedOnDisk { .. })));
        assert_eq!(fs::read(&target).unwrap(), b"created after check");
        assert_eq!(
            write_steps(),
            vec!["produce", "flush", "sync", "check"],
            "新建目标竞争应在 rename 之前被拦下"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unicode_content_survives() {
        let dir = scratch_dir("unicode");
        let target = dir.join("中文.md");
        let content = "第一行\n中文内容 emoji 🚀\nlast\n";

        save_atomic(&target, content).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), content);

        fs::remove_dir_all(&dir).ok();
    }

    /// O-15 时序契约：写内容 → **flush** → sync → rename，四步顺序钉死。
    ///
    /// 为什么只能用步骤序列：若哪天把顺序改成「先 rename 后 flush」或吞掉
    /// flush 的错误，**返回值与落盘结果都看不出问题**——`BufWriter` 的 Drop 会
    /// 在函数返回后补写，只有进程中途没了/掉电才暴露为空文件或半截文件。这类
    /// 时序命题无法用「结果」观测，而耗时断言在本仓不接受（忙机器假红、温热
    /// 假绿）→ 记步骤序列，形状同 app 层 `EditorCore::line_text_calls`，
    /// 生产构建整块不参与编译。
    #[test]
    fn atomic_write_flushes_before_sync_and_rename() {
        let dir = scratch_dir("flush-order");
        let target = dir.join("order.txt");

        clear_write_steps();
        save_atomic(&target, "第一版内容").unwrap();
        assert_eq!(
            write_steps(),
            vec!["produce", "flush", "sync", "rename"],
            "缓冲必须先落到文件，再 sync、再 rename"
        );

        // 跨缓冲阈值（64 KB）的整篇内容必须逐字节完整：BufWriter 用错会截尾
        let big = "中文 emoji 🚀 x\n".repeat(8192);
        assert!(big.len() > SAVE_BUF_BYTES, "样本须超出缓冲才有判别力");
        let big_target = dir.join("big.txt");
        clear_write_steps();
        save_atomic(&big_target, &big).unwrap();
        assert_eq!(
            fs::read_to_string(&big_target).unwrap(),
            big,
            "超阈值内容不得截断"
        );
        assert_eq!(
            write_steps(),
            vec!["produce", "flush", "sync", "rename"],
            "超缓冲阈值的路径同样由本函数单点收口"
        );

        fs::remove_dir_all(&dir).ok();
    }

    // ---------- P19 行动项 3：文档分块原子保存 ----------

    #[test]
    fn document_save_is_byte_identical_to_string_save() {
        let dir = scratch_dir("doc-bytes");
        let doc = Document::from_str("第一行\r\n中文 emoji 🚀\r\n孤立行\n尾行");

        let doc_target = dir.join("via-doc.txt");
        save_document_atomic(&doc_target, &doc).unwrap();

        let str_target = dir.join("via-str.txt");
        save_atomic(&str_target, &doc.to_text()).unwrap();

        assert_eq!(
            fs::read(&doc_target).unwrap(),
            fs::read(&str_target).unwrap(),
            "分块写与全文 String 写必须逐字节一致"
        );
        assert_eq!(fs::read_to_string(&doc_target).unwrap(), doc.to_text());
        // CRLF 文档保存往返：字节原样保留
        assert!(fs::read(&doc_target)
            .unwrap()
            .windows(2)
            .any(|w| w == b"\r\n"));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn chunked_save_overwrites_and_leaves_no_tmp() {
        let dir = scratch_dir("doc-overwrite");
        let target = dir.join("note.md");

        let first = Document::from_str(&"v1 行\n".repeat(5_000));
        save_document_atomic(&target, &first).unwrap();

        let second = Document::from_str("完全不同的第二版内容");
        save_document_atomic(&target, &second).unwrap();

        assert_eq!(fs::read_to_string(&target).unwrap(), second.to_text());
        // P146：临时名带 pid+序号不再可预测——按后缀模式断言目录里
        // 没有任何临时残留
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".editpad-tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "rename 后不得有临时残留: {leftovers:?}"
        );
        // 多块规模的内容（>64KB）也走同一收口
        assert!(
            second.to_text().len() < first.to_text().len(),
            "前置条件：首轮为多块规模"
        );

        fs::remove_dir_all(&dir).ok();
    }

    /// 目标文件名贴着分量上限时，派生出的临时名不能比它更长——否则
    /// `File::create` 以「文件名过长」失败，而目标本身其实可写。
    #[test]
    fn temp_sibling_never_exceeds_the_component_limit() {
        let long = PathBuf::from("C:/x").join(format!("{}.txt", "a".repeat(236)));
        assert_eq!(
            long.file_name().unwrap().len(),
            240,
            "夹具自证：目标名合法但贴着上限"
        );
        let tmp = temp_sibling(&long);
        assert_eq!(tmp.parent(), long.parent(), "临时文件必须与目标同目录");
        assert!(
            tmp.file_name().unwrap().len() <= 240,
            "临时名 {} 字节越过分量上限",
            tmp.file_name().unwrap().len()
        );
        assert!(tmp
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(".editpad-tmp"));
        assert_ne!(tmp, temp_sibling(&long), "每个写者必须独占一个临时名");

        // 普通名字照旧留着可读的基名（排查残留时认得出是谁的）
        let short = temp_sibling(Path::new("C:/x/note.txt"));
        assert!(
            short
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("note.txt."),
            "短名不该被换成匿名基名：{short:?}"
        );
    }

    /// `\\?\` 前缀绕开 MAX_PATH，但单个分量的 255 上限照旧生效 ⇒ 这是
    /// 「目标路径可写、旧临时名写不出」唯一能稳定复现的形状。旧实现的
    /// 临时名长 240＋约 19 字节，`create` 当场失败。
    #[cfg(windows)]
    #[test]
    fn save_succeeds_when_the_target_name_is_at_the_component_limit() {
        let raw = scratch_dir("long-name");
        // 逐字路径（`\\?\`）把字符串原样交给内核：正斜杠在那里非法，
        // 必须先归一成反斜杠，否则得到的是 ERROR_INVALID_NAME（123）而不是
        // 我们要测的分量超长。
        let verbatim = raw.display().to_string().replace('/', "\\");
        let dir = PathBuf::from(format!(r"\\?\{verbatim}"));
        let target = dir.join(format!("{}.txt", "a".repeat(236)));
        assert_eq!(target.file_name().unwrap().len(), 240);

        save_atomic(&target, "长名内容").unwrap();

        assert_eq!(fs::read_to_string(&target).unwrap(), "长名内容");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".editpad-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "不得留下临时残留: {leftovers:?}");
        fs::remove_dir_all(&raw).ok();
    }

    #[test]
    fn failed_document_save_keeps_old_content_intact() {
        let dir = scratch_dir("doc-atomic-fail");
        let old = Document::from_str("old content\n");
        let target = dir.join("config.toml");
        save_document_atomic(&target, &old).unwrap();

        // 同名目录占住目标路径 → 写临时文件必败
        let blocker = dir.join("occupied.toml.editpad-tmp");
        std::fs::create_dir_all(&blocker).unwrap();

        let doomed = Document::from_str("new content that must not land\n");
        assert!(save_document_atomic(&blocker, &doomed).is_err());

        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "old content\n",
            "失败的保存不得破坏既有文件"
        );

        fs::remove_dir_all(&dir).ok();
    }

    // ---------- P67 按编码落盘 ----------

    #[test]
    fn gbk_save_roundtrips_via_encoding_rs() {
        let dir = scratch_dir("gbk-roundtrip");
        let target = dir.join("gbk.txt");
        let text = "第一行中文\nASCII line 2\n尾行";

        let notice = save_document_encoded(&target, &Document::from_str(text), SaveEncoding::Gbk)
            .expect("GBK 保存应成功");
        assert!(!notice.unmappable, "纯中英文本无不可映射字符");

        // 磁盘字节必须真的是 GBK：用 encoding_rs 解码回原文
        let bytes = fs::read(&target).unwrap();
        let (decoded, _, had_errors) = encoding_rs::GBK.decode(&bytes);
        assert!(!had_errors);
        assert_eq!(decoded, text, "GBK 往返必须逐字还原");

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn utf8_bom_save_prefixes_bom_and_keeps_bytes() {
        let dir = scratch_dir("bom-save");
        let target = dir.join("bom.txt");
        let doc = Document::from_str("BOM 内容\n第二行");

        save_document_encoded(&target, &doc, SaveEncoding::Utf8Bom).expect("BOM 保存应成功");

        let bytes = fs::read(&target).unwrap();
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF], "必须以 UTF-8 BOM 开头");
        assert_eq!(&bytes[3..], doc.to_text().as_bytes(), "BOM 后为原样 UTF-8");

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn gbk_unmappable_char_becomes_numeric_reference() {
        let dir = scratch_dir("gbk-unmappable");
        let target = dir.join("emoji.txt");
        let doc = Document::from_str("中文 ok 🚀 tail");

        let notice = save_document_encoded(&target, &doc, SaveEncoding::Gbk)
            .expect("保存应成功（不可映射不失败）");
        assert!(notice.unmappable, "emoji 无法映射 GBK，必须置位告警");

        let bytes = fs::read(&target).unwrap();
        let (decoded, _, had_errors) = encoding_rs::GBK.decode(&bytes);
        assert!(!had_errors, "数值实体本身是合法 GBK");
        assert!(
            decoded.contains("&#"),
            "emoji 应以 &#N; 实体形式存在：{decoded}"
        );
        assert!(decoded.contains("中文 ok") && decoded.contains("tail"));

        fs::remove_dir_all(&dir).ok();
    }

    /// 不可映射字符的数值实体上界是 **3.5 倍输入字节**（2 字节 UTF-8 字符
    /// 的码位落在 1000..2047 时实体为 `&#NNNN;` 7 字节），而不是注释里写的 3 倍。
    /// 原实现把 `encode_from_utf8_to_vec` 的 `OutputFull` 与已读长度一并丢弃，
    /// 溢出部分静默蒸发。取样用希伯来文：Cyrillic/Greek 在 GB2312 里有映射位，
    /// 只有希伯来/阿拉伯/亚美尼亚这一类 2 字节字符才既不可映射、又是 4 位数字。
    #[test]
    fn gbk_long_unmappable_run_is_not_truncated() {
        let dir = scratch_dir("gbk-long-run");
        let target = dir.join("hebrew.txt");
        let text = "א".to_string().repeat(200); // U+05D0，2 字节 UTF-8

        let notice = save_document_encoded(&target, &Document::from_str(&text), SaveEncoding::Gbk)
            .expect("保存应成功");
        assert!(notice.unmappable, "希伯来字母不在 GB2312 映射表内");

        let expected = "&#1488;".repeat(200);
        let bytes = fs::read(&target).unwrap();
        assert_eq!(
            bytes,
            expected.as_bytes(),
            "200 个希伯来字符必须逐个落成实体，尾部不得丢失"
        );

        fs::remove_dir_all(&dir).ok();
    }

    /// 溢出发生在多块文档的中途：可映射的 CJK 与不可映射的亚美尼亚交错，
    /// 逐块写入时每一块的尾巴都得续上（编码器有状态，`last=false` 贯穿全程）。
    #[test]
    fn gbk_mixed_multichunk_document_is_complete() {
        let dir = scratch_dir("gbk-multichunk");
        let target = dir.join("mixed.txt");
        // 9KB CJK（每块都放得下）+ 亚美尼亚段（每块都需要 3.5× 预算）
        let mut text = "中".to_string().repeat(3000);
        text.push_str(&"Ա".to_string().repeat(2000)); // U+0531
        let doc = Document::from_str(&text);
        assert!(doc.chunks().count() > 1, "用例前提：文档必须跨多个 rope 块");

        save_document_encoded(&target, &doc, SaveEncoding::Gbk).expect("保存应成功");

        let bytes = fs::read(&target).unwrap();
        let (decoded, _, had_errors) = encoding_rs::GBK.decode(&bytes);
        assert!(!had_errors, "实体与 GBK 字节都是合法 GBK");
        assert_eq!(
            decoded.matches("&#1329;").count(),
            2000,
            "亚美尼亚段必须完整"
        );
        assert_eq!(
            decoded.chars().filter(|&c| c == '中').count(),
            3000,
            "CJK 段必须完整"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_encoding_labels_match_loader_vocabulary() {
        // 标签与 loader 嗅探口径一致：保存后回填状态栏不产生「新词」
        assert_eq!(SaveEncoding::Utf8.label(), "UTF-8");
        assert_eq!(SaveEncoding::Utf8Bom.label(), "UTF-8(BOM)");
        assert_eq!(SaveEncoding::Gbk.label(), "GBK");
        assert_eq!(SaveEncoding::Utf16Le.label(), "UTF-16LE");
        assert_eq!(SaveEncoding::Utf16Be.label(), "UTF-16BE");
    }

    #[test]
    fn failed_encoded_save_keeps_old_content_intact() {
        // 编码变体同样走原子写：目标被目录占用必败，旧文件原封不动
        let dir = scratch_dir("encoded-atomic");
        let old = Document::from_str("old\n");
        let target = dir.join("note.txt");
        save_document_encoded(&target, &old, SaveEncoding::Utf8Bom).unwrap();

        let blocker = dir.join("occupied.txt.editpad-tmp");
        std::fs::create_dir_all(&blocker).unwrap();

        let doomed = Document::from_str("new\n");
        assert!(save_document_encoded(&blocker, &doomed, SaveEncoding::Gbk).is_err());
        // 目标是 BOM 变体：字节 = BOM 前缀 + 原内容
        assert_eq!(
            fs::read(&target).unwrap(),
            [0xEF, 0xBB, 0xBF]
                .iter()
                .copied()
                .chain(b"old\n".iter().copied())
                .collect::<Vec<u8>>(),
            "失败的保存不得破坏既有文件"
        );

        fs::remove_dir_all(&dir).ok();
    }

    /// E1：UTF-16 分块写盘走同一个原子写收口（produce→flush→sync→rename），
    /// 跨 64KB 写缓冲不截尾，覆盖写后无临时残留，且字节能由共享模型还原。
    #[test]
    fn utf16_save_flushes_before_sync_and_rename_without_truncation() {
        let dir = scratch_dir("utf16-atomic");
        let target = dir.join("wide.txt");
        let text = "中文 😀 🚀 line\r\n第二行\n".repeat(6_000);
        let doc = Document::from_str(&text);
        let encoding = TextEncoding::Utf16Le { bom: true };

        clear_write_steps();
        let notice = save_document_with_encoding(&target, &doc, encoding).unwrap();
        assert_eq!(notice, EncodeNotice::default());
        assert_eq!(
            write_steps(),
            vec!["produce", "flush", "sync", "rename"],
            "UTF-16 分块写也必须先落完缓冲、再 sync、再 rename"
        );
        let bytes = fs::read(&target).unwrap();
        assert!(
            bytes.len() > 64 * 1024 * 2,
            "夹具自证：UTF-16 字节数须明显超过写缓冲，实际 {}",
            bytes.len()
        );
        let (decoded, had_errors) = encoding.decode(&bytes);
        assert!(!had_errors);
        assert_eq!(decoded, text, "跨缓冲 UTF-16 不得截断或错位");

        // 覆盖写成功，且不得残留 .editpad-tmp
        save_document_with_encoding(
            &target,
            &Document::from_str("短内容"),
            TextEncoding::Utf16Be { bom: true },
        )
        .unwrap();
        let short = fs::read(&target).unwrap();
        assert_eq!(short, [0xFE, 0xFF, 0x77, 0xED, 0x51, 0x85, 0x5B, 0xB9]);
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".editpad-tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "UTF-16 保存后不得有临时残留: {leftovers:?}"
        );
        fs::remove_dir_all(&dir).ok();
    }

    // ---------- P127：CJK 传统编码扩展 ----------

    #[test]
    fn legacy_cjk_encodings_round_trip_and_flag_unmappable() {
        // 各编码一个代表性字符 + ASCII：编码后用 encoding_rs 解码应还原
        let cases = [
            (SaveEncoding::Big5, encoding_rs::BIG5, "繁體測試 ascii"),
            (
                SaveEncoding::ShiftJis,
                encoding_rs::SHIFT_JIS,
                "日本語テスト",
            ),
            (SaveEncoding::EucJp, encoding_rs::EUC_JP, "日本語EUC"),
            (SaveEncoding::EucKr, encoding_rs::EUC_KR, "한국어"),
            (SaveEncoding::Gbk, encoding_rs::GBK, "简体中文"),
        ];
        for (enc, rs, text) in cases {
            let dir = std::env::temp_dir().join("editpad-p127-test");
            let _ = std::fs::create_dir_all(&dir);
            let target = dir.join(format!("{}.bin", enc.label()));
            let notice = save_document_encoded(&target, &Document::from_str(text), enc)
                .expect("编码落盘应成功");
            assert!(!notice.unmappable, "{:?} 全部字符可映射", enc);
            let bytes = std::fs::read(&target).expect("读回");
            let (decoded, _, had_errors) = rs.decode(&bytes);
            assert_eq!(decoded, text, "{:?} 往返一致", enc);
            assert!(!had_errors);
            let _ = std::fs::remove_file(&target);
        }
        // emoji 对任何传统编码都不可映射 → 数值实体 + unmappable 置位
        let dir = std::env::temp_dir().join("editpad-p127-test");
        let _ = std::fs::create_dir_all(&dir);
        let target = dir.join("big5-emoji.bin");
        let notice =
            save_document_encoded(&target, &Document::from_str("ok🚀"), SaveEncoding::Big5)
                .expect("落盘成功");
        assert!(notice.unmappable);
        let bytes = std::fs::read(&target).expect("读回");
        let (decoded, _, _) = encoding_rs::BIG5.decode(&bytes);
        assert!(decoded.contains("&#"), "emoji 应以数值实体写入");
        assert!(decoded.starts_with("ok"));
    }
}
