//! 本地文件历史（保存前旧版）：显式覆盖保存的长期后悔药。
//!
//! 存储与快照分开：快照保护「还没保存的内容」，这里保护「已经被保存覆盖掉的旧版」。
//! 每个版本是一个自包含目录（`content.bin` + `meta.toml`），先写临时目录、同步文件、
//! 再整目录原子改名成正式版本；没有可被并发改坏的全局索引。列表只做结构/大小检查，
//! 读取版本时再校验 SHA-256，避免打开面板时把几十 MB 的内容全部读一遍。
//!
//! 限额：单文件不超过 64 MiB、每路径保留最新 20 个、全部内容总量 256 MiB；超限只淘汰
//! 本项目格式的旧版本目录，不碰未知文件。具体数值由调用方在测试里通过 `Limits` 注入。

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::paths::{data_root, normalized_path_key};
use crate::toolkit::{sha256_hex, Sha256};

/// 实例数据目录下的历史目录名。
pub const HISTORY_DIR_NAME: &str = "history";
/// 历史布局版本；读到别的值一律当作损坏记录，不做猜测迁移。
pub const HISTORY_SCHEMA_VERSION: u32 = 1;
/// 单个源文件允许进入历史的大小上限（字节）。
pub const HISTORY_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// 单个路径保留的版本数上限。
pub const HISTORY_MAX_VERSIONS_PER_PATH: usize = 20;
/// 全部路径的内容总量软上限（字节，只算 `content.bin`）。
pub const HISTORY_QUOTA_BYTES: u64 = 256 * 1024 * 1024;

const CONTENT_FILE_NAME: &str = "content.bin";
const META_FILE_NAME: &str = "meta.toml";
const COPY_BUFFER_BYTES: usize = 64 * 1024;
const MAX_META_BYTES: u64 = 64 * 1024;
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
struct Limits {
    max_file_bytes: u64,
    max_per_path: usize,
    quota_bytes: u64,
}

const DEFAULT_LIMITS: Limits = Limits {
    max_file_bytes: HISTORY_MAX_FILE_BYTES,
    max_per_path: HISTORY_MAX_VERSIONS_PER_PATH,
    quota_bytes: HISTORY_QUOTA_BYTES,
};

/// 一个历史版本的元数据。文件格式字段顺序即序列化字段；`schema` 不匹配不读取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryVersion {
    pub schema: u32,
    /// `v<毫秒时间>-<同毫秒序号>`，也是版本目录名。
    pub version_id: String,
    pub captured_unix_ms: u64,
    /// 规范化路径键（`normalized_path_key` 的输出）；目录名是它的 SHA-256。
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// 文件历史失败原因。界面只把 `Display` 当作诊断信息；文案由 app 层决定。
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("history I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("invalid history record: {0}")]
    Invalid(String),
    #[error("history version not found")]
    NotFound,
}

/// 一次捕获的结果。`Duplicate` 表示最新版内容相同，没有新增条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    Stored(HistoryVersion),
    Duplicate(HistoryVersion),
    SkippedLarge,
    SkippedMissing,
}

/// 实例内的文件历史存储。根目录 = 实例数据目录下 `history/`。
#[derive(Debug, Clone)]
pub struct FileHistoryStore {
    root: PathBuf,
}

impl FileHistoryStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// 当前实例的数据目录；取不到数据目录时返回 None（功能降级）。
    pub fn for_instance() -> Option<Self> {
        data_root().map(|root| Self::new(root.join(HISTORY_DIR_NAME)))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn v1_dir(&self) -> PathBuf {
        self.root.join("v1")
    }

    fn key_dir(&self, key_hash: &str) -> PathBuf {
        self.v1_dir().join(key_hash)
    }

    /// 列出某路径的可用条目，最新在前。只验证结构、路径归属和文件大小；
    /// 内容哈希在真正读取版本时再校验，避免只打开列表就整批读盘。
    pub fn list(&self, target: &Path) -> Vec<HistoryVersion> {
        let key_hash = target_key_hash(target);
        let mut entries: Vec<HistoryVersion> = scan_key_dir(&self.key_dir(&key_hash))
            .into_iter()
            .map(|(meta, _)| meta)
            .collect();
        entries.sort_by(|a, b| version_order(b, a));
        entries
    }

    /// 取最新版本元数据（不读内容）。没有条目时 None。
    pub fn latest(&self, target: &Path) -> Option<HistoryVersion> {
        self.list(target).into_iter().next()
    }

    /// 捕获目标文件**当前**的原始字节（调用方在覆盖写入之前调用）。
    /// 缺失/非普通文件（含符号链接）不算错误，返回 SkippedMissing；大于单文件上限
    /// 返回 SkippedLarge。捕获失败返回 Err，调用方不得因此中断保存。
    pub fn capture_file(
        &self,
        target: &Path,
        now_unix_ms: u64,
    ) -> Result<CaptureOutcome, HistoryError> {
        self.capture_with_limits(target, now_unix_ms, DEFAULT_LIMITS)
    }

    fn capture_with_limits(
        &self,
        target: &Path,
        now_unix_ms: u64,
        limits: Limits,
    ) -> Result<CaptureOutcome, HistoryError> {
        let meta = match fs::symlink_metadata(target) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(CaptureOutcome::SkippedMissing)
            }
            Err(err) => return Err(HistoryError::Io(err)),
        };
        if !meta.file_type().is_file() {
            return Ok(CaptureOutcome::SkippedMissing);
        }
        if meta.len() > limits.max_file_bytes {
            return Ok(CaptureOutcome::SkippedLarge);
        }

        let path_key = normalized_path_key(target);
        let key_hash = sha256_hex(path_key.as_bytes());
        let key_dir = self.key_dir(&key_hash);
        fs::create_dir_all(&key_dir)?;
        cleanup_stale_temps(&key_dir);

        // 临时目录在成功改名成正式版本之前一直归属它自己；Drop 负责清理所有早退。
        let mut staging = StagingDir::create(&key_dir)?;
        let content_path = staging.path.join(CONTENT_FILE_NAME);
        let mut output = File::create(&content_path)?;
        let mut input = File::open(target)?;
        let mut hasher = Sha256::new();
        let mut bytes = 0u64;
        let mut buf = [0u8; COPY_BUFFER_BYTES];
        loop {
            let read = input.read(&mut buf)?;
            if read == 0 {
                break;
            }
            bytes = bytes.saturating_add(read as u64);
            if bytes > limits.max_file_bytes {
                // 元数据检查之后文件又长大了：按超过上限处理，删除半截临时目录。
                return Ok(CaptureOutcome::SkippedLarge);
            }
            hasher.update(&buf[..read]);
            output.write_all(&buf[..read])?;
        }
        output.sync_all()?;
        drop(output);
        let sha256 = hasher.finish_hex();

        // 连续相同内容不新增条目。若最新条目的正文本身已损坏，不能把它当
        // “已有同内容”，否则修补记录会被永久跳过；这里顺手校验它的哈希。
        let mut existing = scan_key_dir(&key_dir);
        existing.sort_by(|a, b| version_order(&b.0, &a.0));
        if let Some((latest, _)) = existing.first() {
            if latest.bytes == bytes
                && latest.sha256 == sha256
                && verify_content_file(&key_dir.join(&latest.version_id), latest).is_ok()
            {
                return Ok(CaptureOutcome::Duplicate(latest.clone()));
            }
        }

        // 同一毫秒可以多次捕获：扫描已有同前缀版本，取最大序号 + 1。
        let mut seq = next_sequence(&key_dir, now_unix_ms);
        loop {
            let version_id = format_version_id(now_unix_ms, seq);
            let version = HistoryVersion {
                schema: HISTORY_SCHEMA_VERSION,
                version_id: version_id.clone(),
                captured_unix_ms: now_unix_ms,
                path: path_key.clone(),
                bytes,
                sha256: sha256.clone(),
            };
            write_meta_file(&staging.path, &version)?;
            let final_dir = key_dir.join(&version_id);
            match fs::rename(&staging.path, &final_dir) {
                Ok(()) => {
                    staging.armed = false;
                    self.prune_after_capture(&key_dir, &version, limits);
                    return Ok(CaptureOutcome::Stored(version));
                }
                Err(err) => {
                    // 只有目标已存在这一种失败可以靠换序号重试；其它错误原样上抛。
                    if final_dir.exists() {
                        seq = seq.saturating_add(1);
                        continue;
                    }
                    return Err(HistoryError::Io(err));
                }
            }
        }
    }

    /// 读取并完整校验一个版本（大小 + SHA-256）。找不到或任何不一致都不返回内容。
    pub fn read_version(
        &self,
        target: &Path,
        version_id: &str,
    ) -> Result<(HistoryVersion, Vec<u8>), HistoryError> {
        if parse_version_id(version_id).is_none() {
            return Err(HistoryError::NotFound);
        }
        let key_hash = target_key_hash(target);
        let key_dir = self.key_dir(&key_hash);
        let dir = key_dir.join(version_id);
        if !dir.is_dir() {
            return Err(HistoryError::NotFound);
        }
        let meta = load_meta(&dir, version_id)?;
        if sha256_hex(meta.path.as_bytes()) != key_hash {
            return Err(HistoryError::Invalid(
                "path key does not match record".into(),
            ));
        }
        let content_path = dir.join(CONTENT_FILE_NAME);
        let content_meta = fs::symlink_metadata(&content_path)
            .map_err(|_| HistoryError::Invalid("content is missing".into()))?;
        if !content_meta.file_type().is_file() || content_meta.len() != meta.bytes {
            return Err(HistoryError::Invalid(
                "content size does not match record".into(),
            ));
        }
        let bytes = fs::read(&content_path)?;
        if bytes.len() as u64 != meta.bytes || sha256_hex(&bytes) != meta.sha256 {
            return Err(HistoryError::Invalid(
                "content hash does not match record".into(),
            ));
        }
        Ok((meta, bytes))
    }

    /// 删除某个版本目录（保存失败时回滚刚捕获的版本）。不存在的版本返回
    /// `Ok(false)`；版本 ID 非法时不触碰任何路径。
    pub fn remove_version(&self, target: &Path, version_id: &str) -> Result<bool, HistoryError> {
        if parse_version_id(version_id).is_none() {
            return Ok(false);
        }
        let key_dir = self.key_dir(&target_key_hash(target));
        let dir = key_dir.join(version_id);
        let is_real_dir = fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir());
        if !is_real_dir {
            return Ok(false);
        }
        fs::remove_dir_all(&dir)?;
        let _ = fs::remove_dir(&key_dir);
        Ok(true)
    }

    /// 清空某路径的历史；只删本项目版本目录，未知文件留下。返回删除的版本目录数。
    pub fn clear_file(&self, target: &Path) -> Result<usize, HistoryError> {
        let key_hash = target_key_hash(target);
        remove_versions_in_key_dir(&self.key_dir(&key_hash))
    }

    /// 清空全部路径的历史；同样只删除 `v1/<64位hex>/v<id>/` 形状的目录。
    pub fn clear_all(&self) -> Result<usize, HistoryError> {
        let v1 = self.v1_dir();
        let entries = match fs::read_dir(&v1) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(HistoryError::Io(err)),
        };
        let mut removed = 0usize;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !is_key_dir_name(name) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            removed += remove_versions_in_key_dir(&entry.path())?;
        }
        Ok(removed)
    }

    /// 当前有效历史内容占用的字节数（只算 `content.bin`）。
    pub fn used_bytes(&self) -> u64 {
        let mut total = 0u64;
        for (meta, _) in scan_all_versions(&self.v1_dir()) {
            total = total.saturating_add(meta.bytes);
        }
        total
    }

    fn prune_after_capture(&self, key_dir: &Path, keep: &HistoryVersion, limits: Limits) {
        // 单路径限额：保留最新 N 个，刚写入且 keep 指向的版本绝不参与本轮淘汰。
        let mut entries = scan_key_dir(key_dir);
        entries.sort_by(|a, b| version_order(&a.0, &b.0)); // 旧 → 新
        let mut count = entries.len();
        for (meta, dir) in entries {
            if count <= limits.max_per_path {
                break;
            }
            if meta.version_id == keep.version_id {
                continue;
            }
            if fs::remove_dir_all(&dir).is_ok() {
                count = count.saturating_sub(1);
            }
        }

        // 全局限额：所有路径一起按捕获时间从旧到新淘汰；删除失败时不假装回收了。
        let keep_dir = key_dir.join(&keep.version_id);
        let mut all = scan_all_versions(&self.v1_dir());
        all.sort_by(|a, b| version_order(&a.0, &b.0));
        let mut total: u64 = all
            .iter()
            .fold(0u64, |acc, (meta, _)| acc.saturating_add(meta.bytes));
        for (meta, dir) in all {
            if total <= limits.quota_bytes {
                break;
            }
            if dir == keep_dir {
                continue;
            }
            if fs::remove_dir_all(&dir).is_ok() {
                total = total.saturating_sub(meta.bytes);
            }
        }
    }
}

fn target_key_hash(target: &Path) -> String {
    sha256_hex(normalized_path_key(target).as_bytes())
}

fn format_version_id(now_unix_ms: u64, seq: u32) -> String {
    format!("v{now_unix_ms:013}-{seq:03}")
}

/// 版本 ID 只允许本项目生成的形状：`v<数字>-<数字>`，杜绝路径分隔符与 `..`。
fn parse_version_id(id: &str) -> Option<(u64, u32)> {
    let rest = id.strip_prefix('v')?;
    let (stamp, seq) = rest.split_once('-')?;
    if stamp.is_empty() || seq.is_empty() {
        return None;
    }
    if !stamp.bytes().all(|b| b.is_ascii_digit()) || !seq.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((stamp.parse().ok()?, seq.parse().ok()?))
}

fn version_order(a: &HistoryVersion, b: &HistoryVersion) -> Ordering {
    let seq_a = parse_version_id(&a.version_id)
        .map(|(_, seq)| seq)
        .unwrap_or(0);
    let seq_b = parse_version_id(&b.version_id)
        .map(|(_, seq)| seq)
        .unwrap_or(0);
    a.captured_unix_ms
        .cmp(&b.captured_unix_ms)
        .then_with(|| seq_a.cmp(&seq_b))
        .then_with(|| a.version_id.cmp(&b.version_id))
}

fn next_sequence(key_dir: &Path, now_unix_ms: u64) -> u32 {
    let prefix = format!("v{now_unix_ms:013}-");
    let mut max_seq: Option<u32> = None;
    let Ok(entries) = fs::read_dir(key_dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(seq) = rest.parse::<u32>() else {
            continue;
        };
        max_seq = Some(max_seq.map_or(seq, |current| current.max(seq)));
    }
    max_seq.map_or(0, |seq| seq.saturating_add(1))
}

fn is_key_dir_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

struct StagingDir {
    path: PathBuf,
    armed: bool,
}

impl StagingDir {
    fn create(parent: &Path) -> io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let counter = TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        for attempt in 0..16u32 {
            let name = format!(".tmp-{}-{nanos}-{counter}-{attempt}", std::process::id());
            let path = parent.join(name);
            match fs::create_dir(&path) {
                Ok(()) => {
                    return Ok(Self { path, armed: true });
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique history temporary directory",
        ))
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn cleanup_stale_temps(key_dir: &Path) {
    let Ok(entries) = fs::read_dir(key_dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(".tmp-") || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        let stale = now
            .duration_since(modified)
            .is_ok_and(|age| age >= STALE_TEMP_AGE);
        if stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn load_meta(dir: &Path, expected_id: &str) -> Result<HistoryVersion, HistoryError> {
    let meta_path = dir.join(META_FILE_NAME);
    let meta_fs = fs::symlink_metadata(&meta_path)
        .map_err(|_| HistoryError::Invalid("metadata is missing".into()))?;
    if !meta_fs.file_type().is_file() || meta_fs.len() > MAX_META_BYTES {
        return Err(HistoryError::Invalid(
            "metadata file is not a small regular file".into(),
        ));
    }
    let raw = fs::read_to_string(&meta_path)?;
    let meta: HistoryVersion = toml::from_str(&raw)
        .map_err(|err| HistoryError::Invalid(format!("metadata is not valid TOML: {err}")))?;
    if meta.schema != HISTORY_SCHEMA_VERSION {
        return Err(HistoryError::Invalid(format!(
            "unsupported history schema {}",
            meta.schema
        )));
    }
    if meta.version_id != expected_id {
        return Err(HistoryError::Invalid(
            "version id does not match directory".into(),
        ));
    }
    let Some((stamp, _)) = parse_version_id(&meta.version_id) else {
        return Err(HistoryError::Invalid("malformed version id".into()));
    };
    if meta.captured_unix_ms != stamp {
        return Err(HistoryError::Invalid(
            "captured time does not match version id".into(),
        ));
    }
    if meta.path.is_empty() {
        return Err(HistoryError::Invalid("record has an empty path key".into()));
    }
    if meta.bytes > HISTORY_MAX_FILE_BYTES {
        return Err(HistoryError::Invalid(
            "record exceeds the per-file history limit".into(),
        ));
    }
    if meta.sha256.len() != 64
        || !meta
            .sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(HistoryError::Invalid("malformed content digest".into()));
    }
    Ok(meta)
}

fn write_meta_file(dir: &Path, version: &HistoryVersion) -> Result<(), HistoryError> {
    let serialized = toml::to_string(version)
        .map_err(|err| HistoryError::Invalid(format!("cannot serialize metadata: {err}")))?;
    let mut file = File::create(dir.join(META_FILE_NAME))?;
    file.write_all(serialized.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// 扫描一个路径键目录下的结构性有效版本（不校验内容哈希）。
fn scan_key_dir(key_dir: &Path) -> Vec<(HistoryVersion, PathBuf)> {
    let Some(key_name) = key_dir.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    if !is_key_dir_name(key_name) || !key_dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(key_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if parse_version_id(name).is_none() || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = entry.path();
        let Ok(meta) = load_meta(&dir, name) else {
            continue;
        };
        if sha256_hex(meta.path.as_bytes()) != key_name {
            continue;
        }
        let Ok(content_meta) = fs::symlink_metadata(dir.join(CONTENT_FILE_NAME)) else {
            continue;
        };
        if !content_meta.file_type().is_file() || content_meta.len() != meta.bytes {
            continue;
        }
        out.push((meta, dir));
    }
    out
}

fn scan_all_versions(v1_dir: &Path) -> Vec<(HistoryVersion, PathBuf)> {
    let Ok(entries) = fs::read_dir(v1_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_key_dir_name(name) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        out.extend(scan_key_dir(&entry.path()));
    }
    out
}

/// 删除一个路径键目录下的所有版本目录（包括元数据损坏的版本），未知文件不动。
fn remove_versions_in_key_dir(key_dir: &Path) -> Result<usize, HistoryError> {
    let entries = match fs::read_dir(key_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(HistoryError::Io(err)),
    };
    let mut removed = 0usize;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if parse_version_id(name).is_none() || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        fs::remove_dir_all(entry.path())?;
        removed += 1;
    }
    let _ = fs::remove_dir(key_dir); // 目录里如果还有未知文件，删除失败是预期结果。
    Ok(removed)
}

fn verify_content_file(dir: &Path, meta: &HistoryVersion) -> Result<(), HistoryError> {
    let content_path = dir.join(CONTENT_FILE_NAME);
    let content_meta = fs::symlink_metadata(&content_path)?;
    if !content_meta.file_type().is_file() || content_meta.len() != meta.bytes {
        return Err(HistoryError::Invalid(
            "content size does not match record".into(),
        ));
    }
    let mut file = File::open(&content_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; COPY_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    if hasher.finish_hex() != meta.sha256 {
        return Err(HistoryError::Invalid(
            "content hash does not match record".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        crate::test_scratch::dir(&format!("file-history-{tag}"))
    }

    fn capture(
        store: &FileHistoryStore,
        target: &Path,
        now: u64,
        content: &[u8],
    ) -> CaptureOutcome {
        fs::write(target, content).unwrap();
        store.capture_file(target, now).unwrap()
    }

    fn stored_id(outcome: CaptureOutcome) -> String {
        match outcome {
            CaptureOutcome::Stored(meta) => meta.version_id,
            other => panic!("expected Stored, got {other:?}"),
        }
    }

    #[test]
    fn captures_raw_bytes_and_round_trips_them_newest_first() {
        let root = scratch("roundtrip");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("note.txt");
        let first = b"old\r\nbytes\0\xE4\xB8\xAD";
        let second = "第二版\n".as_bytes();

        let id1 = stored_id(capture(&store, &target, 1_000, first));
        fs::write(&target, second).unwrap();
        let id2 = stored_id(store.capture_file(&target, 2_000).unwrap());

        let listed = store.list(&target);
        assert_eq!(listed.len(), 2, "每次覆盖前各留一版");
        assert_eq!(listed[0].version_id, id2);
        assert_eq!(listed[1].version_id, id1);
        let (meta1, bytes1) = store.read_version(&target, &id1).unwrap();
        assert_eq!(bytes1, first, "原始字节必须逐字节保留");
        assert_eq!(meta1.bytes, first.len() as u64);
        assert_eq!(meta1.path, normalized_path_key(&target));
        let (_, bytes2) = store.read_version(&target, &id2).unwrap();
        assert_eq!(bytes2, second);
    }

    #[test]
    fn consecutive_identical_content_is_not_stored_twice_but_any_later_is() {
        let root = scratch("duplicate");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("same.txt");
        fs::write(&target, b"a").unwrap();
        assert!(matches!(
            store.capture_file(&target, 1).unwrap(),
            CaptureOutcome::Stored(_)
        ));
        assert!(matches!(
            store.capture_file(&target, 2).unwrap(),
            CaptureOutcome::Duplicate(_)
        ));
        assert_eq!(store.list(&target).len(), 1);

        fs::write(&target, b"b").unwrap();
        assert!(matches!(
            store.capture_file(&target, 3).unwrap(),
            CaptureOutcome::Stored(_)
        ));
        fs::write(&target, b"a").unwrap();
        assert!(matches!(
            store.capture_file(&target, 4).unwrap(),
            CaptureOutcome::Stored(_)
        ));
        assert_eq!(
            store.list(&target).len(),
            3,
            "A→B→A 不是连续相同，第三次要留"
        );
    }

    #[test]
    fn missing_directories_and_oversized_files_are_skipped_without_records() {
        let root = scratch("skip");
        let store = FileHistoryStore::new(root.join("history"));
        let missing = root.join("absent.txt");
        assert_eq!(
            store.capture_file(&missing, 1).unwrap(),
            CaptureOutcome::SkippedMissing
        );
        assert_eq!(store.list(&missing).len(), 0);

        let dir = root.join("a-directory");
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            store.capture_file(&dir, 1).unwrap(),
            CaptureOutcome::SkippedMissing
        );

        let big = root.join("big.log");
        let file = File::create(&big).unwrap();
        file.set_len(HISTORY_MAX_FILE_BYTES + 1).unwrap();
        assert_eq!(
            store.capture_file(&big, 1).unwrap(),
            CaptureOutcome::SkippedLarge
        );
        assert_eq!(store.list(&big).len(), 0, "超限文件在读取前就应被跳开");
    }

    #[test]
    fn duplicate_detection_does_not_trust_a_corrupt_latest_record() {
        let root = scratch("corrupt-latest");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("note.txt");
        let id = stored_id(capture(&store, &target, 10, b"abc"));
        let content = root
            .join("history/v1")
            .join(target_key_hash(&target))
            .join(&id)
            .join(CONTENT_FILE_NAME);
        fs::write(&content, b"abd").unwrap(); // 同大小、不同内容

        let out = store.capture_file(&target, 20).unwrap();
        assert!(
            matches!(out, CaptureOutcome::Stored(_)),
            "损坏的最新版不能吞掉新捕获"
        );
        assert_eq!(store.list(&target).len(), 2);
    }

    #[test]
    fn tampered_content_is_rejected_on_read_even_when_the_size_matches() {
        let root = scratch("tamper");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("note.txt");
        let id = stored_id(capture(&store, &target, 10, b"abcdef"));
        let content = root
            .join("history/v1")
            .join(target_key_hash(&target))
            .join(&id)
            .join(CONTENT_FILE_NAME);
        fs::write(&content, b"abcdeg").unwrap();
        let err = store.read_version(&target, &id).unwrap_err();
        assert!(
            matches!(err, HistoryError::Invalid(_)),
            "哈希不符必须拒绝读取"
        );
        assert!(
            store.latest(&target).is_some(),
            "列表不读正文，仍由读取这一步拒绝"
        );
    }

    #[test]
    fn malformed_meta_and_truncated_content_are_not_listed() {
        let root = scratch("malformed");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("note.txt");
        let id1 = stored_id(capture(&store, &target, 10, b"one"));
        let id2 = stored_id(capture(&store, &target, 20, b"two"));
        let key_dir = root.join("history/v1").join(target_key_hash(&target));
        fs::write(key_dir.join(&id1).join(CONTENT_FILE_NAME), b"o").unwrap();
        fs::write(key_dir.join(&id2).join(META_FILE_NAME), "not = [toml").unwrap();
        assert_eq!(
            store.list(&target).len(),
            0,
            "截断内容与坏元数据都不能伪装成可用版本"
        );
        assert!(matches!(
            store.read_version(&target, &id1),
            Err(HistoryError::Invalid(_))
        ));
        assert!(matches!(
            store.read_version(&target, &id2),
            Err(HistoryError::Invalid(_))
        ));
    }

    #[test]
    fn per_path_limit_keeps_the_newest_twenty() {
        let root = scratch("per-path-cap");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("log.txt");
        let mut ids = Vec::new();
        for i in 0..23u64 {
            fs::write(&target, format!("version-{i:02}")).unwrap();
            ids.push(stored_id(store.capture_file(&target, 1_000 + i).unwrap()));
        }
        let listed = store.list(&target);
        assert_eq!(listed.len(), HISTORY_MAX_VERSIONS_PER_PATH);
        assert_eq!(listed.first().unwrap().version_id, *ids.last().unwrap());
        assert!(
            !listed.iter().any(|m| m.version_id == ids[0]),
            "最旧三份应已淘汰"
        );
        assert!(store.read_version(&target, &ids[2]).is_err());
        assert!(store.read_version(&target, &ids[3]).is_ok());
    }

    #[test]
    fn global_quota_evicts_oldest_across_paths_and_keeps_the_new_one() {
        let root = scratch("global-quota");
        let store = FileHistoryStore::new(root.join("history"));
        let limits = Limits {
            max_file_bytes: 100,
            max_per_path: 10,
            quota_bytes: 9,
        };
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        let mut all = Vec::new();
        for (i, (target, body)) in [
            (&a, &b"aaa"[..]),
            (&a, &b"aab"[..]),
            (&b, &b"bbb"[..]),
            (&b, &b"bbc"[..]),
            (&b, &b"bbd"[..]),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(target, body).unwrap();
            let out = store
                .capture_with_limits(target, 1_000 + i as u64, limits)
                .unwrap();
            let CaptureOutcome::Stored(meta) = out else {
                panic!("expected stored, got {out:?}");
            };
            all.push((target.clone(), meta.version_id));
        }
        let mut remaining = Vec::new();
        for (target, id) in &all {
            if store.read_version(target, id).is_ok() {
                remaining.push((target, id));
            }
        }
        // 3+3+3+3+3=15 → 删最旧两份到 9；刚写入的 bbd 必须在。
        assert_eq!(remaining.len(), 3, "全局只应留下最新三份");
        assert!(
            remaining.iter().any(|(_, id)| **id == all[4].1),
            "刚捕获的版本不能被本轮淘汰"
        );
        assert!(remaining
            .iter()
            .all(|(_, id)| **id != all[0].1 && **id != all[1].1));
    }

    #[test]
    fn clear_one_path_keeps_other_paths_and_unknown_files() {
        let root = scratch("clear");
        let store = FileHistoryStore::new(root.join("history"));
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        stored_id(capture(&store, &a, 1, b"a-old"));
        stored_id(capture(&store, &b, 1, b"b-old"));
        let a_key_dir = root.join("history/v1").join(target_key_hash(&a));
        fs::write(a_key_dir.join("keep-me.txt"), b"foreign").unwrap();
        fs::write(root.join("history/v1/keep-root.txt"), b"foreign").unwrap();

        let removed = store.clear_file(&a).unwrap();
        assert_eq!(removed, 1);
        assert!(store.list(&a).is_empty());
        assert_eq!(store.list(&b).len(), 1, "别的路径不受影响");
        assert_eq!(fs::read(a_key_dir.join("keep-me.txt")).unwrap(), b"foreign");
        assert!(root.join("history/v1/keep-root.txt").is_file());
    }

    #[test]
    fn clear_all_removes_only_project_version_directories() {
        let root = scratch("clear-all");
        let store = FileHistoryStore::new(root.join("history"));
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        stored_id(capture(&store, &a, 1, b"a-old"));
        stored_id(capture(&store, &b, 1, b"b-old"));
        let foreign = root.join("history/v1/not-a-key/foreign.bin");
        fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        fs::write(&foreign, b"foreign").unwrap();

        assert_eq!(store.clear_all().unwrap(), 2);
        assert!(store.list(&a).is_empty());
        assert!(store.list(&b).is_empty());
        assert_eq!(fs::read(&foreign).unwrap(), b"foreign");
    }

    #[test]
    fn version_ids_cannot_escape_the_store_and_existing_files_are_not_touched() {
        let root = scratch("traversal");
        let store = FileHistoryStore::new(root.join("history"));
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        stored_id(capture(&store, &a, 1, b"x"));
        stored_id(capture(&store, &b, 1, b"x"));

        for bad in ["../b.txt", "v1/../../b.txt", "", "latest", "v1-0/.."] {
            assert!(matches!(
                store.read_version(&a, bad),
                Err(HistoryError::NotFound)
            ));
        }
        let outside = root.join("outside.txt");
        fs::write(&outside, b"untouched").unwrap();
        fs::write(
            root.join("history/v1")
                .join(target_key_hash(&a))
                .join("v0000000000099-000"),
            b"a regular file squatting on a version-name",
        )
        .unwrap();
        // 同名普通文件不是版本目录，列表应忽略它；读取也不能删改它。
        assert_eq!(store.list(&a).len(), 1);
        assert!(store.read_version(&a, "v0000000000099-000").is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"untouched");
    }

    #[test]
    fn used_bytes_counts_only_structurally_valid_versions() {
        let root = scratch("used");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("note.txt");
        stored_id(capture(&store, &target, 1, b"12"));
        fs::write(&target, b"34567").unwrap();
        stored_id(store.capture_file(&target, 2).unwrap());
        assert_eq!(store.used_bytes(), 7);
    }

    #[test]
    fn remove_version_deletes_only_the_requested_version_and_keeps_unknown_files() {
        let root = scratch("remove-version");
        let store = FileHistoryStore::new(root.join("history"));
        let target = root.join("note.txt");
        let first = stored_id(capture(&store, &target, 1, b"one"));
        let second = stored_id(capture(&store, &target, 2, b"two"));
        let key_dir = root.join("history/v1").join(target_key_hash(&target));
        let foreign = key_dir.join("keep-me.txt");
        fs::write(&foreign, b"foreign").unwrap();

        assert!(store.remove_version(&target, &first).unwrap());
        assert!(!store.remove_version(&target, &first).unwrap());
        assert!(store.read_version(&target, &first).is_err());
        assert!(store.read_version(&target, &second).is_ok());
        assert_eq!(fs::read(&foreign).unwrap(), b"foreign");
        assert!(store
            .remove_version(&target, "../escape")
            .is_ok_and(|removed| !removed));
        assert!(fs::read(&foreign).is_ok(), "非法版本 ID 不得触碰任何文件");
    }
}
