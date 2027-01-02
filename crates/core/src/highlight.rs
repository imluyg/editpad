//! 逐行懒高亮 —— 「逐行高亮状态机」思想的检查点版本。
//!
//! syntect 的解析本质是顺序的；编辑器却需要**视口随机访问**。
//! 做法：每隔 [`STRIDE`] 行保存一个 `(ParseState, HighlightState)` 检查点，
//! 取第 N 行时从最近检查点最多前进 STRIDE 行；沿途的行文本由调用方
//! 通过闭包从 rope 文档即时供给（本模块不持有文本）。
//!
//! 失效策略：第 L 行发生编辑 ⇒ 从 L 起（含）所有行状态作废——
//! 检查点截断到 L/STRIDE+1 个，逐行缓存丢弃键 >= L 的条目。

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use syntect::highlighting::{HighlightIterator, HighlightState, Highlighter, Theme, ThemeSet};
use syntect::parsing::{ParseState, ScopeStack, SyntaxDefinition, SyntaxSet};

use crate::syntaxes::{DOCKERFILE, LOG, POWERSHELL, TOML};

/// 检查点间距（行）。
pub const STRIDE: usize = 128;
/// 逐行状态缓存上限，超出即整体清空。
const LINE_CACHE_CAP: usize = 8192;
/// 浅色主题，配合编辑器的浅色背景。
const LIGHT_THEME_NAME: &str = "InspiredGitHub";
/// 深色主题（syntect 默认包内置），配合编辑器的深色背景。
const DARK_THEME_NAME: &str = "base16-ocean.dark";

static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
static LIGHT_THEME: OnceLock<Theme> = OnceLock::new();
static DARK_THEME: OnceLock<Theme> = OnceLock::new();
/// 高亮器代次的全局单调计数（P12）。
///
/// 代次必须跨实例单调：`set_language`/重新打开文件会整体换掉高亮器，
/// 若每个实例都从 0 起算，旧实例在途的后台补建结果（代次 0）会被
/// 新实例（也是代次 0）误认成自己的。全局计数器保证不重号。
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// 行文本不含换行符，因此使用 nonewlines 变体的语法定义。
fn syntax_set() -> &'static SyntaxSet {
    SYNTAX_SET.get_or_init(|| {
        // P22 第一批：默认包 + 内嵌迷你语法（Log/TOML）合并初始化，
        // 仍走本 OnceLock 懒加载路径，不破坏检查点机制与启动开销模型。
        // 2026-10-16 档1 加第三份 Dockerfile——默认包实测**没有**这门语法
        // （75 个语法的名字里不存在 "Dockerfile"），此前别名表与嗅探都指着它，
        // 于是 Dockerfile 一直走纯文本。
        let mut builder = SyntaxSet::load_defaults_nonewlines().into_builder();
        for (yaml, fallback) in [
            (LOG, "Editpad Log"),
            (TOML, "Editpad TOML"),
            (DOCKERFILE, "Editpad Dockerfile"),
            (POWERSHELL, "Editpad PowerShell"),
        ] {
            match SyntaxDefinition::load_from_str(yaml, false, Some(fallback)) {
                Ok(def) => builder.add(def),
                // 内嵌语法写错只损失该格式配色，绝不拖垮编辑器
                Err(error) => eprintln!("内嵌语法 {fallback} 加载失败: {error}"),
            }
        }
        builder.build()
    })
}

fn theme(dark: bool) -> &'static Theme {
    fn load(name: &str) -> Theme {
        let themes = ThemeSet::load_defaults();
        themes.themes.get(name).cloned().unwrap_or_else(|| {
            themes
                .themes
                .values()
                .next()
                .cloned()
                .expect("内置主题非空")
        })
    }
    if dark {
        DARK_THEME.get_or_init(|| load(DARK_THEME_NAME))
    } else {
        LIGHT_THEME.get_or_init(|| load(LIGHT_THEME_NAME))
    }
}

/// 一段同色文本：行内字符列区间 `[start_col, end_col)` 与前景色（RGBA 0..1）。
#[derive(Debug, Clone, PartialEq)]
pub struct StyledRun {
    pub start_col: usize,
    pub end_col: usize,
    pub color: [f32; 4],
}

type State = (ParseState, HighlightState);

/// P161：行内容哈希（产物缓存命中的防御键）。DefaultHasher 每次新建
/// 哈希一行文本（百字节级）纳秒量级，相对一次 parse_line 可忽略。
fn hash_text(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// 可选语言下的懒高亮器。
pub struct LazyHighlighter {
    syntax_name: String,
    /// 主题明暗档：配色在解析期由主题烘焙进 [`StyledRun`]，换主题必须
    /// 走 [`Self::set_dark_mode`] 整体重建（状态、缓存、代次一并换新）。
    dark: bool,
    /// checkpoints[k] = 解析完第 `k*STRIDE - 1` 行后的状态；`[0]` 为初始态。
    checkpoints: Vec<State>,
    /// P289：`invalidate_from_declared` 暂存的"编辑点之后那一段检查点尾巴"。
    /// `(at, tail, lines)`：`tail[0]` 是**旧文档**下进入第 `at*STRIDE` 行时的状态，
    /// `lines` 是暂存当时的总行数。等重建正好推进到第 `at` 档时比一次
    /// `ParseState`：相等且总行数没变 ⇒ 该档之后的内容与上下文都未被这次
    /// 编辑波及，整段尾巴原样接回（省掉"每敲一个字符把整篇重铺一遍"）；
    /// 不等或行数变了 ⇒ 丢弃，行为与改前一致。
    stale_tail: Option<(usize, Vec<State>, usize)>,
    /// 行后状态缓存：key = 已解析完的行号。
    line_cache: HashMap<usize, State>,
    /// P61 渐进上色：可视区**近似**行后状态缓存（key = 行号）。
    /// 与精确 `line_cache` 严格隔离——近似状态绝不被精确路径消费，
    /// 精确铺建到达后调用方自然改用精确结果，近似条目沦为死键
    /// （容量超限整体清空）。任何失效（编辑）整体清空。
    approx_line_cache: HashMap<usize, State>,
    /// P161 着色片段**产物**缓存：key = 行号，值 = (行内容哈希, runs)。
    /// 此前 `styled_line` 每次调用都现跑 `parse_line` + `HighlightIterator`，
    /// 而绘制层对每个可见行每帧调用一次——光标闪烁/滚动/打字帧都在为
    /// 未变的行重复付出 ~75µs/行的解析成本。失效与 `line_cache` 同源：
    /// `invalidate_from`（全部正文突变的唯一汇点）按行截断/带垫付截断；
    /// 内容哈希是对「汇点不变量意外破缺」的廉价保险——命中但哈希不符
    /// 即重算，绝不返回旧文配色。
    runs_cache: HashMap<usize, (u64, Vec<StyledRun>)>,
    /// P161 近似路径的产物缓存（与精确 `runs_cache` 严格隔离，理由同
    /// `approx_line_cache`）：编辑整体清空，容量超限整体清空。
    approx_runs_cache: HashMap<usize, (u64, Vec<StyledRun>)>,
    /// 补建时被垫付空行的起始行号（P23）：文档当时在此结束，档位内
    /// 之后的部分是垫付的。任何失效发生时，含垫付的检查点一并截掉，
    /// 杜绝「跳到文末 → 文档增长 → 从脏检查点续算」的错色。
    phantom_from: Option<usize>,
    /// 高亮器代次（P12）：任何失效（编辑）都会换新号。后台分批补建
    /// 的在途结果按它过滤——代次不符即整体丢弃，杜绝拿旧文档状态
    /// 覆盖新文档。全局单调计数保证跨实例也不重号。
    generation: u64,
    /// P165：编译期选择器缓存的宿主（syntect 主题选择器在首次高亮时
    /// 编译并留在 Highlighter 内）。此前 styled_line / styled_line_approx
    /// / advance_checkpoints 每次调用都 `Highlighter::new`——缓存随实例
    /// 用完即弃，逐行高亮重复付选择器编译。主题是 'static（OnceLock），
    /// 字段直接持有；克隆走手写 [`Clone for LazyHighlighter`]（新建实例，
    /// 缓存在使用方线程懒重建——与克隆前行为一致）。
    highlighter: Highlighter<'static>,
}

// Highlighter 非 Clone（内部选择器缓存不可复制），手写 Clone：结构与
// 状态缓存照抄，Highlighter 换全新实例——选择器编译是纯函数式的
// （只依赖 dark 档主题），懒重建不改变任何高亮产出。
impl Clone for LazyHighlighter {
    fn clone(&self) -> Self {
        Self {
            syntax_name: self.syntax_name.clone(),
            dark: self.dark,
            checkpoints: self.checkpoints.clone(),
            stale_tail: None,
            line_cache: self.line_cache.clone(),
            approx_line_cache: self.approx_line_cache.clone(),
            runs_cache: self.runs_cache.clone(),
            approx_runs_cache: self.approx_runs_cache.clone(),
            phantom_from: self.phantom_from,
            generation: self.generation,
            highlighter: Highlighter::new(theme(self.dark)),
        }
    }
}

// ParseState/HighlightState 在 fancy-regex 后端下均为纯数据字段
// （Vec/Option/String/ScopeStack），可安全跨线程搬运——后台补建依赖
// 此性质；此处编译期钉住，后端更换时第一时间暴露。
#[cfg(test)]
#[allow(dead_code)]
fn _assert_highlighter_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<LazyHighlighter>();
}

impl std::fmt::Debug for LazyHighlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 内部状态体积可观且无调试价值，只输出摘要
        f.debug_struct("LazyHighlighter")
            .field("syntax_name", &self.syntax_name)
            .field("checkpoints", &self.checkpoints.len())
            .field("cached_lines", &self.line_cache.len())
            .field("cached_runs", &self.runs_cache.len())
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl LazyHighlighter {
    /// 按文件扩展名构造；找不到对应语法则返回 None（调用方走纯文本路径）。
    pub fn new(extension: &str) -> Option<Self> {
        let ext = extension.trim_start_matches('.').to_ascii_lowercase();
        let syntax = syntax_set().find_syntax_by_extension(&ext)?;
        Some(Self::from_syntax(syntax.clone()))
    }

    /// 按语法名构造（P22）：别名层与嗅探层的落点，
    /// 名字必须来自 [`syntax_for_extension`] / [`sniff_language`] / 内置索引。
    pub fn new_by_name(name: &str) -> Option<Self> {
        let syntax = syntax_set().find_syntax_by_name(name)?;
        Some(Self::from_syntax(syntax.clone()))
    }

    fn from_syntax(syntax: syntect::parsing::SyntaxReference) -> Self {
        Self::from_syntax_in(syntax, false)
    }

    fn from_syntax_in(syntax: syntect::parsing::SyntaxReference, dark: bool) -> Self {
        let highlighter = Highlighter::new(theme(dark));
        let initial = (
            ParseState::new(&syntax),
            HighlightState::new(&highlighter, ScopeStack::new()),
        );
        Self {
            syntax_name: syntax.name.clone(),
            dark,
            checkpoints: vec![initial],
            stale_tail: None,
            line_cache: HashMap::new(),
            approx_line_cache: HashMap::new(),
            runs_cache: HashMap::new(),
            approx_runs_cache: HashMap::new(),
            phantom_from: None,
            generation: next_generation(),
            highlighter,
        }
    }

    pub fn syntax_name(&self) -> &str {
        &self.syntax_name
    }

    /// 当前明暗档。
    pub fn is_dark(&self) -> bool {
        self.dark
    }

    /// 切换明暗主题档：换主题必须整体重建——检查点里的解析状态与行
    /// 缓存中的配色都由旧主题烘焙，绝不能复用。新实例自带新代次，
    /// 在途的后台补建结果按代次过滤自然作废。同档调用是 no-op。
    pub fn set_dark_mode(&mut self, dark: bool) {
        if self.dark == dark {
            return;
        }
        let syntax = syntax_set()
            .find_syntax_by_name(&self.syntax_name)
            .expect("语法名来自构造期，必然存在");
        *self = Self::from_syntax_in(syntax.clone(), dark);
    }

    /// 当前代次（P12）：后台补建结果按它过滤。
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// 已保存的检查点数（含初始态 `[0]`）。
    pub fn checkpoints_len(&self) -> usize {
        self.checkpoints.len()
    }

    /// 覆盖第 `line_idx` 行还缺几个检查点档位（0 = 已就绪）。
    pub fn strides_missing(&self, line_idx: usize) -> usize {
        (line_idx / STRIDE + 1).saturating_sub(self.checkpoints.len())
    }

    /// 是否还有「真实行组成的完整档位」可建（P12）：后台补建是否还有活干。
    ///
    /// 文档尾部不足一档的残余永远不算——那部分留给同步路径按需处理
    /// （≤1 档，成本与日常随机访问相同），因此本值为 false 即代表
    /// 后台分批可以收工。
    pub fn needs_background_pave(&self, total_lines: usize) -> bool {
        // P147：下一档 = 检查点 k=len，覆盖 [(len-1)*STRIDE, len*STRIDE)，
        // 含全真实行 ⟺ len*STRIDE ≤ total_lines（与 advance_checkpoints
        // 的截停条件同式；检查点覆盖约定见 styled_line）
        self.checkpoints.len() * STRIDE <= total_lines
    }

    /// 第 `line_idx` 行（含）之后的状态全部作废。
    ///
    /// 除按行截断外，还把「补建时垫付过空行」的尾部检查点一并截掉
    /// （P23）：那些状态缺了文档后来长出来的真实行，续算会错色。
    /// 垫付只可能发生在最后一次补建的末档，重建成本 ≤ 一个档位。
    pub fn invalidate_from(&mut self, line_idx: usize) {
        self.invalidate_from_inner(line_idx, None, 0);
    }

    /// P289：带申报的失效入口。`total_lines` 是**编辑后**的总行数；调用方只在
    /// 「新文档里仅第 `line_idx` 行内容变了、其余行原样不动、行数也没变」时才走
    /// 这条（打字路径正是如此）。满足申报时把编辑点之后的检查点档暂存起来，
    /// 等重建推进到那一档再比状态（见 `Self::splice_stale_tail`，私有方法故不链）。
    /// 不满足申报的编辑（换行、粘贴跨行、撤销…）一律调 [`Self::invalidate_from`]，
    /// 行为与本改动之前逐字相同。
    pub fn invalidate_from_single_line(&mut self, line_idx: usize, total_lines: usize) {
        self.invalidate_from_inner(line_idx, Some(line_idx), total_lines);
    }

    fn invalidate_from_inner(
        &mut self,
        line_idx: usize,
        declared: Option<usize>,
        total_lines: usize,
    ) {
        // P12：编辑即换代——在途的后台补建结果回来后对不上号，整体丢弃
        self.generation = next_generation();
        // P61：近似状态全部作废（基于旧文档内容，且与精确路径隔离的
        // 独立缓存——整体清空最简单，可视区会在后续帧重新近似）
        self.approx_line_cache.clear();
        // P161：两份产物缓存与状态缓存同寿命——近似整体清空（同上），
        // 精确按行截断（含垫付区，口径与下方 line_cache 完全一致）
        self.approx_runs_cache.clear();
        let mut keep = line_idx / STRIDE + 1;
        if let Some(p) = self.phantom_from {
            // 检查点 k 覆盖 [k*STRIDE, (k+1)*STRIDE)；含垫付行的档位全部不要
            keep = keep.min((p / STRIDE).max(1));
        }
        // P289：截断之前先把尾巴存下来。三个条件缺一不可——
        // ① 有申报；② 无垫付档（垫付空行不是真实内容，接回会错色）；
        // ③ 尾巴首档的入口行严格在改动行之后。
        match declared {
            Some(last_changed)
                if self.phantom_from.is_none()
                    && keep * STRIDE > last_changed
                    && keep < self.checkpoints.len() =>
            {
                // 单行编辑的常态（每次按键都会走到这里）：旧写法 `[keep..].to_vec()`
                // 把尾部所有 ParseState/HighlightState 深拷贝一份（State 内部含
                // Vec/String/ScopeStack），紧接着下面的 truncate 又把原件丢掉。
                // split_off 直接把尾段所有权移进 stale_tail，前缀原位留下，零深拷贝。
                let tail = self.checkpoints.split_off(keep);
                self.stale_tail = Some((keep, tail, total_lines));
            }
            _ => {
                self.stale_tail = None;
                self.checkpoints.truncate(keep.max(1));
            }
        }
        if let Some(p) = self.phantom_from.take() {
            // 行缓存里落在垫付区之后的条目同样不可信
            self.line_cache.retain(|k, _| *k < line_idx && *k < p);
            self.runs_cache.retain(|k, _| *k < line_idx && *k < p);
        } else {
            self.line_cache.retain(|k, _| *k < line_idx);
            self.runs_cache.retain(|k, _| *k < line_idx);
        }
    }

    /// 计算第 `line_idx` 行的着色片段。
    ///
    /// * `total_lines`：当前文档总行数（调用方传 `Document::line_count()`）；
    /// * `target_text`：该行的不含换行文本；
    /// * `text_of(i)`：跨越未缓存中间行时按需索取第 i 行文本
    ///   （只需对 `i < total_lines` 有效）。
    ///
    /// 补建检查点时按整档位推进，但文档末尾未必对齐档位——越过
    /// `total_lines` 的部分以空行垫付（状态机语义等价于「文档在此后
    /// 没有内容」；文档增长时 `invalidate_from` 会先截掉这些垫付检查点，
    /// 不会污染新行的配色）。此前实现会拿越界行号去问调用方，触发
    /// ropey 的越界 panic（P23：>128 行的高亮文件跳到文末必崩）。
    pub fn styled_line(
        &mut self,
        line_idx: usize,
        target_text: &str,
        total_lines: usize,
        text_of: &mut dyn FnMut(usize) -> String,
    ) -> Vec<StyledRun> {
        // P161：产物命中直接返回——跳过 Highlighter 构造与整行解析。
        // 内容哈希不符（汇点不变量意外破缺）则照常重算并覆盖旧条目。
        if let Some((hash, runs)) = self.runs_cache.get(&line_idx) {
            if *hash == hash_text(target_text) {
                return runs.clone();
            }
        }
        let ss = syntax_set();
        // P165：复用实例——选择器缓存在多次调用间存续（此前每次调用
        // 重建，缓存用完即弃）。借用是字段级的，与下方 checkpoints/
        // line_cache 的读写不相交。
        let highlighter = &self.highlighter;

        // 补齐缺失的检查点（大跳转时一次性补齐沿途所有档位）
        while self.checkpoints.len() * STRIDE <= line_idx {
            // P147：新检查点 k 从上一档末尾 (k-1)*STRIDE 行推进——曾从
            // k*STRIDE 起步，每个新检查点丢掉整整一档（STRIDE 行）的语法
            // 上下文：跨档未闭合的注释/字符串状态全丢，大跳转错色；且
            // [k*STRIDE, line_idx) 区间在下方走线时被二次解析
            let start = (self.checkpoints.len() - 1) * STRIDE;
            let (mut parse, mut highlight) =
                self.checkpoints.last().cloned().expect("初始检查点恒存在");
            let real_end = (start + STRIDE).min(total_lines);
            for i in start..real_end {
                advance(&mut parse, &mut highlight, &text_of(i), ss, highlighter);
            }
            // 档位内越过文末的部分垫空行，保持「检查点 k = 第 k*STRIDE-1 行
            // 后状态」的不变量（供 invalidate_from 的整除算术使用）
            for _ in real_end..start + STRIDE {
                advance(&mut parse, &mut highlight, "", ss, highlighter);
            }
            if real_end < start + STRIDE {
                // 记录垫付起点：下次失效时含垫付的档位会被整体截掉
                self.phantom_from = Some(real_end);
            }
            self.checkpoints.push((parse, highlight));
            Self::splice_stale_tail(&mut self.checkpoints, &mut self.stale_tail, total_lines);
        }

        // 起点：上一行的后状态有缓存则零步直达；否则从最近检查点推进
        let sequential_hit = line_idx > 0 && self.line_cache.contains_key(&(line_idx - 1));
        let (mut parse, mut highlight) = if sequential_hit {
            self.line_cache[&(line_idx - 1)].clone()
        } else {
            let ck = line_idx / STRIDE;
            self.checkpoints[ck].clone()
        };
        let walk_from = if sequential_hit {
            line_idx
        } else {
            (line_idx / STRIDE) * STRIDE
        };
        for i in walk_from..line_idx {
            advance(&mut parse, &mut highlight, &text_of(i), ss, highlighter);
        }

        // 解析目标行：HighlightIterator 直接产出 (Style, 文本片段)
        let ops = parse.parse_line(target_text, ss).unwrap_or_default();
        let regions = HighlightIterator::new(&mut highlight, &ops[..], target_text, highlighter);

        let mut runs: Vec<StyledRun> = Vec::new();
        let mut char_pos = 0usize;
        for (style, segment) in regions {
            let start_col = char_pos;
            char_pos += segment.chars().count();
            if end_reached(start_col, char_pos) {
                continue;
            }
            let color = [
                style.foreground.r as f32 / 255.0,
                style.foreground.g as f32 / 255.0,
                style.foreground.b as f32 / 255.0,
                style.foreground.a as f32 / 255.0,
            ];
            match runs.last_mut() {
                Some(last) if last.color == color && last.end_col == start_col => {
                    last.end_col = char_pos;
                }
                _ => runs.push(StyledRun {
                    start_col,
                    end_col: char_pos,
                    color,
                }),
            }
        }

        if self.line_cache.len() >= LINE_CACHE_CAP {
            self.line_cache.clear();
        }
        self.line_cache.insert(line_idx, (parse, highlight));

        // P161：产物随状态同批入缓存（容量口径同 line_cache）
        if self.runs_cache.len() >= LINE_CACHE_CAP {
            self.runs_cache.clear();
        }
        self.runs_cache
            .insert(line_idx, (hash_text(target_text), runs.clone()));

        runs
    }

    /// 内联补建预算：调用线程（UI）单次最多现算的缺失档位数。
    ///
    /// 一个档位 = STRIDE 行 ≈ 10ms 量级（实测 75µs/行），是既有热路径
    /// 的可接受上限；超过即说明用户做了大跳转，必须降级 + 转后台分批。
    pub const MAX_INLINE_STRIDES: usize = 1;

    /// 与 [`styled_line`](Self::styled_line) 相同，但补建预算受限（P12）。
    ///
    /// 缺失档位数超过 `max_inline_strides` 时**不做任何补建**，返回
    /// `None`——调用方应以无色渲染该行并安排后台分批补建，而不是在
    /// UI 线程上一次性冻结数十秒。
    pub fn styled_line_limited(
        &mut self,
        line_idx: usize,
        target_text: &str,
        total_lines: usize,
        max_inline_strides: usize,
        text_of: &mut dyn FnMut(usize) -> String,
    ) -> Option<Vec<StyledRun>> {
        if self.strides_missing(line_idx) > max_inline_strides {
            return None;
        }
        Some(self.styled_line(line_idx, target_text, total_lines, text_of))
    }

    /// P61 渐进上色：可视区**近似**上色——从 `anchor` 行的全新语法状态
    /// 出发推进到 `line_idx`（沿途行状态进 `approx_line_cache`，连续滚动
    /// 时逐行 O(1) 延续），解析目标行并缓存终态。
    ///
    /// 与精确路径的关系：**不建检查点、不读写 `line_cache`**——近似状态
    /// 存独立缓存，绝不会污染精确路径（[`Self::styled_line`] 的
    /// sequential_hit 只看 line_cache）。取舍：多行构造（跨行注释/
    /// 字符串）跨 `anchor` 的前几行可能错色；后台精确铺建到达该行后，
    /// 调用方优先取精确结果自然替换。
    ///
    /// * `anchor`：近似状态起点（调用方传可视区首行）；`line_idx <
    ///   anchor` 时按 `line_idx == anchor` 处理（全新状态直解目标行）。
    /// * 成本：连续滚动每新行一次 parse_line（≈75µs 量级）；跳转后首帧
    ///   最多一个视口的行推进（几十行 × 75µs，远小于 UI 冻结阈值）。
    pub fn styled_line_approx(
        &mut self,
        line_idx: usize,
        anchor: usize,
        target_text: &str,
        total_lines: usize,
        text_of: &mut dyn FnMut(usize) -> String,
    ) -> Vec<StyledRun> {
        // P161：近似产物命中直接返回（内容哈希防御，见 runs_cache 注释）；
        // 隔离在 approx_runs_cache，绝不供精确路径消费
        if let Some((hash, runs)) = self.approx_runs_cache.get(&line_idx) {
            if *hash == hash_text(target_text) {
                return runs.clone();
            }
        }
        let ss = syntax_set();
        // P165：复用实例（同 styled_line）
        let highlighter = &self.highlighter;
        let syntax = syntax_set()
            .find_syntax_by_name(&self.syntax_name)
            .expect("语法名来自构造期，必然存在");

        // 起点：上一行的近似终态（连续滚动逐行延续）；否则从 anchor 的
        // 全新语法状态推进 anchor..line_idx（行文本按需索取）
        let (mut parse, mut highlight) = if line_idx > 0 {
            match self.approx_line_cache.get(&(line_idx - 1)) {
                Some(state) => state.clone(),
                None => {
                    let mut state = (
                        ParseState::new(syntax),
                        HighlightState::new(highlighter, ScopeStack::new()),
                    );
                    let from = anchor.min(line_idx);
                    for i in from..line_idx {
                        if i >= total_lines {
                            break;
                        }
                        advance(&mut state.0, &mut state.1, &text_of(i), ss, highlighter);
                    }
                    state
                }
            }
        } else {
            (
                ParseState::new(syntax),
                HighlightState::new(highlighter, ScopeStack::new()),
            )
        };

        // 解析目标行：与精确路径同一产出管线
        let ops = parse.parse_line(target_text, ss).unwrap_or_default();
        let regions = HighlightIterator::new(&mut highlight, &ops[..], target_text, highlighter);

        let mut runs: Vec<StyledRun> = Vec::new();
        let mut char_pos = 0usize;
        for (style, segment) in regions {
            let start_col = char_pos;
            char_pos += segment.chars().count();
            if end_reached(start_col, char_pos) {
                continue;
            }
            let color = [
                style.foreground.r as f32 / 255.0,
                style.foreground.g as f32 / 255.0,
                style.foreground.b as f32 / 255.0,
                style.foreground.a as f32 / 255.0,
            ];
            match runs.last_mut() {
                Some(last) if last.color == color && last.end_col == start_col => {
                    last.end_col = char_pos;
                }
                _ => runs.push(StyledRun {
                    start_col,
                    end_col: char_pos,
                    color,
                }),
            }
        }

        // 终态入近似缓存（下一行延续）；容量超限整体清空（同 line_cache）
        if self.approx_line_cache.len() >= LINE_CACHE_CAP {
            self.approx_line_cache.clear();
        }
        self.approx_line_cache.insert(line_idx, (parse, highlight));

        // P161：近似产物同批入缓存（容量口径同 approx_line_cache）
        if self.approx_runs_cache.len() >= LINE_CACHE_CAP {
            self.approx_runs_cache.clear();
        }
        self.approx_runs_cache
            .insert(line_idx, (hash_text(target_text), runs.clone()));

        runs
    }

    /// 从当前检查点继续向后补建，一次最多 `max_strides` 个档位（P12）。
    ///
    /// 只用**真实存在**的行、只建**完整**的档位——起点越过文档末尾或
    /// 剩余不足一个整档位时停止（返回已建数量），因此本方法永远不会
    /// 产生垫付空行、不触碰 `Self::phantom_from` 语义；
    /// 文档尾部不足一档的部分留给同步路径按需处理（≤1 档，成本与
    /// 日常随机访问相同）。
    ///
    /// 这是后台分批补建的推进原语：每批调用一次，批间可检查取消标志、
    /// 上报进度。不改变代次——补建不是失效。
    pub fn advance_checkpoints(
        &mut self,
        max_strides: usize,
        total_lines: usize,
        text_of: &mut dyn FnMut(usize) -> String,
    ) -> usize {
        let ss = syntax_set();
        // P165：复用实例（同 styled_line）——后台铺建批内多档共享选择器缓存
        let highlighter = &self.highlighter;
        let mut built = 0usize;
        while built < max_strides {
            // P147：下一档 = 检查点 k=len，覆盖 [(len-1)*STRIDE, len*STRIDE)
            // ——曾从 len*STRIDE 起步（与 styled_line 的补建起点同病），
            // 后台铺建的检查点同样每档丢一档语法上下文
            let start = (self.checkpoints.len() - 1) * STRIDE;
            if start + STRIDE > total_lines {
                break; // 剩余不足一个完整档位：交给同步路径
            }
            let (mut parse, mut highlight) =
                self.checkpoints.last().cloned().expect("初始检查点恒存在");
            for i in start..start + STRIDE {
                advance(&mut parse, &mut highlight, &text_of(i), ss, highlighter);
            }
            self.checkpoints.push((parse, highlight));
            Self::splice_stale_tail(&mut self.checkpoints, &mut self.stale_tail, total_lines);
            built += 1;
        }
        built
    }

    /// 推进一档之后试接回尾巴——自由函数而非方法：`styled_line` / `advance_checkpoints`
    /// 里 `&self.highlighter` 的不可变借用还在生效，方法要 `&mut self` 会撞车；
    /// 只借这两个字段则各取所需（与本文件既有的字段级借用口径一致）。
    fn splice_stale_tail(
        checkpoints: &mut Vec<State>,
        stale_tail: &mut Option<(usize, Vec<State>, usize)>,
        total_lines: usize,
    ) {
        let Some((at, lines_at_stash)) = stale_tail.as_ref().map(|t| (t.0, t.2)) else {
            return;
        };
        if checkpoints.len() <= at {
            return; // 还没推到那一档，留着等
        }
        if checkpoints.len() != at + 1 || total_lines != lines_at_stash {
            *stale_tail = None; // 已越过，或行数变了：不再有机会安全接回
            return;
        }
        let Some((_, tail, _)) = stale_tail.take() else {
            return;
        };
        let Some(first) = tail.first() else { return };
        if checkpoints[at].0 == first.0 {
            checkpoints.extend_from_slice(&tail[1..]);
        }
    }
}

fn end_reached(start: usize, end: usize) -> bool {
    end <= start
}

// ---------- 语言解析：归属覆盖 + 扩展名别名 + 文件名约定 + 首行判据 ----------

/// 内置索引**判错**时的自维护纠正表：扩展名 → 语法名，优先于内置索引。
///
/// 为什么需要它：`find_syntax_by_extension` 是 `syntaxes.iter().rev().find(...)`
/// （syntect `syntax_set.rs:186`），同名列**表尾赢**。实测内置包 75 个语法里
/// `h` 同时被 C++/C/Objective-C++/Objective-C 声明，Objective-C 排在最后 ⇒
/// `.h` 判成 Objective-C，C/C++ 项目的头文件按 ObjC 关键字表上色。
///
/// 只登记有**正确答案**的那一格：`.s` 内置表里给 R（Lisp 也声明了 `s`），但
/// `.s` 的真实归属是汇编，而内置包根本没有汇编语法——硬定给 Lisp 或 R 只是换一种
/// 错，所以不覆盖，留给「手动指定语言」那一档（用户自己判才不会有假答案）。
const EXT_OVERRIDE: &[(&str, &str)] = &[("h", "C++")];

/// 内置扩展索引未覆盖时的自维护别名表：扩展名 → 语法名。
///
/// 顺序无关（全表精确匹配）。两张表的分工：`EXT_OVERRIDE` 修内置索引判错的，
/// `ALIAS_TABLE` 补内置索引查不到的。
///
/// 「借道」的口径＝**只借语法家族相同的**，注释与字符串边界必须一致，否则
/// 上色会看错、Ctrl+Q 会写坏：
/// * ini/cfg/conf 借 TOML 只是「节名+键值+字符串」的近似着色（`;` 注释不识别），已知取舍；
/// * ts/mts/cts/mjs/cjs 借 JavaScript——TypeScript 是 JS 超集，多的只是类型标注，
///   注释与引号边界逐字相同。**tsx/jsx 刻意不借**（一度借了又撤）：JS 语法把
///   `</div>` 里的 `/` 当正则字面量的起点，那个状态跨行存活——现量过：JSX 行之后
///   的 `}` 整行染成字符串色、再下一行的前 15 列还困在那一段里。这不是"少一色"，
///   是把对的代码染成错的。判据由 `p450_jsx_is_not_borrowed_because_js_leaks_state` 钉；
/// * scss/less 借 CSS、jsonc/json5 借 JSON（`//` 与块注释是它们的扩展，反过来不成立：
///   CSS 语法不认 `//` 但也不会因此染错下一行）——两支都跑过「跨行不泄漏」的实测，
///   见 `p450_borrowed_css_and_json_families_do_not_leak_across_lines`；
/// * `.env` 与 `.gitconfig` 借 TOML（`KEY=value` 与 `#` 注释），登记在
///   [`sniff_language`] 的约定文件名那一支（这类点文件取不到扩展名）。
///
/// 刻意**不**登记的：`lock`（Cargo/poetry.lock 是 TOML、Gemfile.lock 是 YAML、
/// composer.lock 是 JSON——一个扩展名三种家族，硬借就是判错）、`csv`/`tsv`
/// （内置包没有表格语法，借任何一家都是错的）、`gitignore`（没有对应语法，
/// 且它的「注释」就是 `#`，与 Plain Text 一样不值得专门染色）。
///
/// ⚠️ 实测有 5 条**被内置索引遮蔽**（`markdown`/`md`/`mk`/`yml`/`txt`——内置包自己
/// 就声明了它们，`syntax_for_extension` 走到第二层即返回，别名永远读不到）。留着是因为
/// 它们与内置判定**同值**，作用是「哪天内置包不声明了仍有人接住」；真正的风险是反过来的：
/// 若有人把某条的目标改成别的值，改动会**静默不生效**。那一格由用例
/// `p454_no_alias_is_shadowed_with_a_conflicting_target` 钉住，改之前它会先红。
const ALIAS_TABLE: &[(&str, &str)] = &[
    ("log", "Editpad Log"),
    ("markdown", "Markdown"),
    ("md", "Markdown"),
    ("toml", "Editpad TOML"),
    ("ini", "Editpad TOML"),
    ("cfg", "Editpad TOML"),
    ("conf", "Editpad TOML"),
    ("mk", "Makefile"),
    ("yml", "YAML"),
    ("dockerfile", "Editpad Dockerfile"),
    ("txt", "Plain Text"),
    ("ts", "JavaScript"),
    ("mts", "JavaScript"),
    ("cts", "JavaScript"),
    ("mjs", "JavaScript"),
    ("cjs", "JavaScript"),
    ("scss", "CSS"),
    ("less", "CSS"),
    ("jsonc", "JSON"),
    ("json5", "JSON"),
    // 档2：内置包没有 PowerShell，本仓自己内嵌一份（不是借道，是真语法的一档子集）
    ("ps1", "Editpad PowerShell"),
    ("psm1", "Editpad PowerShell"),
    ("psd1", "Editpad PowerShell"),
    // Luau（Roblox 的 Lua 超集）借 Lua：多的只是类型标注与 `continue`，`--` 行注释与
    // 引号边界逐字相同。现量记一笔：内置 Lua 语法在**引号不闭合**时会把串状态带过行尾，
    // 但那是 `.lua` 本尊同样的病、且触发物是语法错误的代码 ⇒ 不是借道新增的东西，
    // 与 tsx/jsx 那格（正确代码被染错）不同，所以不否决。两条都由用例钉。
    ("luau", "Lua"),
];

/// 扩展名 → 语法名：纠正表 → syntect 内建扩展索引 → 别名表。
pub fn syntax_for_extension(ext: &str) -> Option<String> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    if let Some((_, name)) = EXT_OVERRIDE.iter().find(|(needle, _)| *needle == ext) {
        return Some((*name).to_owned());
    }
    if let Some(syntax) = syntax_set().find_syntax_by_extension(&ext) {
        return Some(syntax.name.clone());
    }
    ALIAS_TABLE
        .iter()
        .find(|(alias, _)| *alias == ext)
        .map(|(_, name)| name.to_string())
}

/// shebang 解释器名 → 语法名候选（按序取第一个内置存在的）。
/// 名字以 syntect 默认包实测为准（Bash 语法的实名是
/// 「Bourne Again Shell (bash)」，另有 Shell-Unix-Generic 兜底）。
fn shebang_candidates(base: &str) -> &'static [&'static str] {
    match base {
        "bash" | "sh" | "zsh" | "dash" => &["Bourne Again Shell (bash)", "Shell-Unix-Generic"],
        "python" | "python3" | "python2" => &["Python"],
        "perl" => &["Perl"],
        "ruby" => &["Ruby"],
        "node" | "nodejs" => &["JavaScript"],
        _ => &[],
    }
}

/// 无扩展名 / 扩展名无解时按内容嗅探语法（P22 第一批）：
/// 约定文件名、shebang、`<?xml`、JSON 前缀启发、YAML 文档分隔符。只读样本前 4KB。
pub fn sniff_language(sample: &str, file_name: Option<&str>) -> Option<String> {
    // 约定文件名优先于内容（大小写不敏感）。
    //
    // 点后缀的那一批（`.env`/`.bashrc`/`.gitconfig`）以前够不着：Rust 的
    // `Path::extension()` 对「以 . 开头且只有一个点」的名字返回 None，所以
    // syntect 内置表里 bash 声明的 `.bashrc`/`.profile` 那些扩展名**永远查不到**，
    // 只能在这里按整名认。
    if let Some(name) = file_name {
        match name.to_ascii_lowercase().as_str() {
            "dockerfile" => return Some("Editpad Dockerfile".to_owned()),
            "makefile" | "gnumakefile" | "bsdmakefile" => return Some("Makefile".to_owned()),
            ".env" | ".gitconfig" => return Some("Editpad TOML".to_owned()),
            ".bashrc" | ".bash_profile" | ".bash_login" | ".profile" | ".textmate_init" => {
                return Some("Bourne Again Shell (bash)".to_owned())
            }
            _ => {}
        }
    }

    // 只读样本前 4KB；切点压在多字节字符中间时退到前一个字符边界。
    // 旧写法 get(..4096).unwrap_or(sample) 会在这时退回整份样本，
    // 让 4KB 之后的引号/冒号参与 JSON 启发，结果取决于切点是否压中边界。
    let mut head_end = sample.len().min(4096);
    while head_end > 0 && !sample.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let head = &sample[..head_end];
    let trimmed = head.trim_start();

    // shebang：取解释器路径末段（剥 env、剥 .exe）
    if let Some(rest) = trimmed.strip_prefix("#!") {
        let mut tokens = rest.split_whitespace();
        let mut interp = tokens.next().unwrap_or("").to_ascii_lowercase();
        if interp == "env" || interp.ends_with("/env") || interp.ends_with("\\env") {
            interp = tokens.next().unwrap_or_default().to_ascii_lowercase();
        }
        let base = interp.rsplit(['/', '\\']).next().unwrap_or("");
        let base = base.strip_suffix(".exe").unwrap_or(base);
        for candidate in shebang_candidates(base) {
            if let Some(syntax) = syntax_set().find_syntax_by_name(candidate) {
                return Some(syntax.name.clone());
            }
        }
        return None;
    }

    // XML 声明
    if trimmed.starts_with("<?xml") {
        return Some("XML".to_owned());
    }

    // YAML 文档分隔符开头
    if let Some(rest) = trimmed.strip_prefix("---") {
        let after = rest.chars().next();
        if after.is_none() || after == Some('\n') || after == Some('\r') {
            return Some("YAML".to_owned());
        }
    }

    // JSON 前缀启发：首非空白是 { 或 [ 且样本同时含引号与冒号
    if let Some(first) = trimmed.chars().next() {
        if (first == '{' || first == '[') && head.contains('"') && head.contains(':') {
            return Some("JSON".to_owned());
        }
    }

    None
}

/// 不参与首行判定的语法名。
///
/// 内置包里 19 个语法带 `first_line_match`，实测 18 条都是高信噪判据
/// （shebang、`<?php`、`-*- Mode: C -*-`、`%YAML`、`This is pdfTeX, Version `……），
/// 只有 Textile 那条是一个**裸词且不锚定**：`textile`——于是一段首行写着
/// "Just some prose about textile history" 的散文会被判成 Textile。
/// 这一格不是猜的，是把 19 条判据逐条对 12 句真实首行跑出来的。
const FIRST_LINE_EXCLUDED: &[&str] = &["Textile"];

/// 按**首行内容**判语言：交给 syntect 内置包自带的 `first_line_match`。
///
/// 这一层是 2026-10-16 档1 补的：此前手写嗅探只覆盖 5 个解释器加
/// `<?xml`/`---`/`{`，而内置包早就带了 19 条判据（PHP/HTML/C/Go/AppleScript/
/// LaTeX Log/Diff/YAML……）一条没用上。`find_syntax_by_first_line` 自带
/// `OnceCell` 缓存与 BOM 剥离，且只吃首行，成本与手写层同量级。
pub fn first_line_language(sample: &str) -> Option<String> {
    // 「首行」= 编辑器的那一行：行界按七个字符的全集判、CRLF 当一个单元（定案
    // R-11／R-22），复用 [`crate::search::for_each_line_until`] 取第一段即早退。
    // 旧写法 `sample.lines().next()` 只认 LF 与 CRLF ⇒ CR-only 或含 VT/FF/NEL/LS/PS
    // 的样本会把第二行一起当首行喂给判据，而内置 `first_line_match` 里的 `.`/`.+`
    // 跨得到那些字符（正则默认只有 `\n` 例外）⇒ 实测
    // `"Top of file\rThis is pdfTeX, Version 3.14"` 被整份判成 LaTeX Log，
    // 而编辑器里首行是"Top of file"（哪条判据都不该中）。
    let mut first_len: Option<usize> = None;
    let _ = crate::search::for_each_line_until(sample, |_, line| {
        // 首行永远从样本开头起算，所以记下长度再切即可（回调的借用出不了它自己的作用域）
        first_len = Some(line.len());
        std::ops::ControlFlow::Break(())
    });
    let first = &sample[..first_len?];
    if first.is_empty() {
        return None;
    }
    let syntax = syntax_set().find_syntax_by_first_line(first)?;
    if FIRST_LINE_EXCLUDED.contains(&syntax.name.as_str()) {
        return None;
    }
    Some(syntax.name.clone())
}

/// 统一入口：给定路径（可空）与解码后文本样本，返回应使用的语法名。
///
/// 四层，从「最可信」到「最兜底」：扩展名（含纠正表与别名表）→ 约定文件名/shebang
/// 等手写嗅探 → 内置 `first_line_match`。前一层命中即返回，扩展名永远压过内容。
pub fn resolve_language(path: Option<&Path>, sample: &str) -> Option<String> {
    if let Some(path) = path {
        if let Some(ext) = path.extension().and_then(std::ffi::OsStr::to_str) {
            if let Some(name) = syntax_for_extension(ext) {
                return Some(name);
            }
        }
    }
    let file_name = path
        .and_then(Path::file_name)
        .and_then(std::ffi::OsStr::to_str);
    if let Some(name) = sniff_language(sample, file_name) {
        return Some(name);
    }
    first_line_language(sample)
}

/// 手动表（档3b）的查键侧：先整文件名（小写），再扩展名（小写、不带点）。
///
/// 两个键都查是因为**写入侧与阅读侧看到的形状不同**：用户在 `notes`（无扩展名）
/// 那页选了语言，记的是整文件名；而他手改 `config.toml` 时更可能写 `h = "C++"`
/// 这种扩展名形式。只查一半就会出现"表里有值、永远取不到"的那种静默失效——
/// 本仓已被这一族咬过（别名表里那个不存在的 `"Dockerfile"`）。
pub fn syntax_override_lookup(
    overrides: &HashMap<String, String>,
    path: Option<&Path>,
) -> Option<String> {
    if overrides.is_empty() {
        return None;
    }
    let path = path?;
    if let Some(name) = path.file_name().and_then(std::ffi::OsStr::to_str) {
        if let Some(hit) = overrides.get(&name.to_lowercase()) {
            return Some(hit.clone());
        }
    }
    if let Some(ext) = path.extension().and_then(std::ffi::OsStr::to_str) {
        if let Some(hit) = overrides.get(&ext.to_lowercase()) {
            return Some(hit.clone());
        }
    }
    None
}

/// 手动表的写入侧键：有扩展名记扩展名（一次指定管住同类全部文件，与主流编辑器的
/// `files.associations` 同口径），否则记整文件名（`.env`/`Dockerfile` 这类
/// `Path::extension()` 取不到的名字）。未命名页返回 `None` ⇒ 没地方记，
/// 调用方就该把这次指定说成"只作用本页"。
pub fn syntax_override_write_key(path: Option<&Path>) -> Option<String> {
    let path = path?;
    if let Some(ext) = path.extension().and_then(std::ffi::OsStr::to_str) {
        let ext = ext.trim().to_lowercase();
        if !ext.is_empty() {
            return Some(ext);
        }
    }
    let name = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)?
        .trim()
        .to_lowercase();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// 统一入口的第二形态：先问手动表，再走自动判定那三层。
///
/// 手动那一层**压过一切**（包括扩展名）——用户明确选过的东西不该被扩展名或内容
/// 推翻，否则「自动判定」的面板就成了摆设。
pub fn resolve_language_with(
    overrides: &HashMap<String, String>,
    path: Option<&Path>,
    sample: &str,
) -> Option<String> {
    if let Some(name) = syntax_override_lookup(overrides, path) {
        return Some(name);
    }
    resolve_language(path, sample)
}

/// 全部可选语法名（内置包 + 本仓内嵌），**按名字排序**。
///
/// 给「手动指定语言」那一格当数据源：扩展名判错、或者内容根本看不出来时，
/// 用户得有一个能自己选的地方。排序是契约的一部分——命令面板条目带的是**下标**，
/// 下标必须在「面板建条目那一帧」与「执行那一帧」之间稳定，所以这里不能返回
/// 语法集的内部顺序（那会随 `into_builder` 的注入顺序变）。
pub fn available_syntax_names() -> Vec<String> {
    let mut names: Vec<String> = syntax_set()
        .syntaxes()
        .iter()
        .map(|s| s.name.clone())
        .collect();
    names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    names
}

/// 语法名 → 行注释前缀（Ctrl+Q 用）。`None` ＝这门语法**没有**行注释。
///
/// 为什么这张表住在 core：判据本身与 GUI 无关，而它决定「往正文里写哪几个字符」，
/// 只有钉得住的用例能证明它不写错。
///
/// ⚠️ 键必须是 syntect 的**真实语法名**（内置包 75 个名字实测在
/// `crates/core/src/highlight.rs` 顶部注释与本模块用例里各钉了一份）。此前这张表
/// 混进了一整批 VS Code 的名（`shellscript`/`bash`/`toml`/`ini`/`properties`），
/// 内置包里根本没有这些名字 ⇒ bash/Makefile/TOML/Haskell/Lisp/Clojure/MATLAB/
/// LaTeX/ASP/AppleScript 全落到 `_ => "//"` 那一支——也就是往 `#` 系与 `--` 系
/// 语言里插 `//`。前缀取值按内置包 metadata 里的 `TM_COMMENT_START` 对照过：
/// C/C++/C#/D/Go/Java/JS/Groovy 是 `// `，**CSS 只有 `/* */`**，dosbatch 是
/// `rem `/`:: `，Erlang 是 `% `，Haskell 是 `-- `，Clojure/Lisp 是 `; `，ASP 是 `' `。
/// 从内置 metadata 取这门语法的行注释前缀（**去掉尾随空格**）。拿不到＝`None`。
///
/// 为什么要有这一档：`COMMENT_PREFIX_TABLE` 只登记了 30 来门，表外的一切此前直接落
/// `//` 那个**猜**——内置包里 45 门语法自带 `TM_COMMENT_START`，一条没用过。现量：
/// 表外又带 metadata 的门里，`Ruby Haml` 被猜成 `//`（它真正的前缀是 `/`）。
///
/// 为什么这一档只能排在手写表**之后**：表里每一条都是做过的决定。`Batch File` 那格
/// 明知内置给 `rem ` 仍选 `::`（见 [`COMMENT_PREFIX_TABLE`] 上方的注释），让内置数据
/// 压过来等于把上一轮记档的取舍静默推回去。
fn metadata_line_comment(name: &str) -> Option<&'static str> {
    let ss = syntax_set();
    let syntax = ss.find_syntax_by_name(name)?;
    let scoped = ss
        .metadata()
        .metadata_for_scope(std::slice::from_ref(&syntax.scope));
    // ⚠️ 这里**不走** `ScopedMetadata::line_comment()`：那个方法的返回值按 `&self`
    // 推生命周期，而 `scoped` 是本函数的局部变量 ⇒ 拿到的是"引用局部数据"的 &str，
    // 编不过（E0515）。直接读它的公开字段（元素是 `&'static MetadataSet`）就能把
    // 'static 带出来。取法与那个方法逐字一致：按匹配顺序取第一个有值的。
    let raw = scoped
        .items
        .iter()
        .find_map(|(_, set)| set.items.line_comment.as_deref())?;
    // ⚠️ `trim_end` 是契约的一半：内置存的是 `"// "`／`"# "`（带一个空格），
    // 而 `toggle_line_comment` 自己在前缀后再补一个空格 ⇒ 不去掉就写两个空格；
    // 解包那一半按 `prefix.len()` 剥，也会剥错位。由
    // `p456_no_prefix_ever_carries_a_trailing_space` 全局守着。
    // 空串前缀一律当"没有"：往行首写一个空字符串没意义。
    let trimmed = raw.trim_end();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// 语法名 → 行注释前缀（Ctrl+Q 用）。`None` ＝这门语法**没有**行注释。
///
/// 为什么这张表住在 core：判据本身与 GUI 无关，而它决定「往正文里写哪几个字符」，
/// 只有钉得住的用例能证明它不写错。
///
/// ⚠️ 键必须是 syntect 的**真实语法名**（内置包 75 个名字实测在
/// `crates/core/src/highlight.rs` 顶部注释与本模块用例里各钉了一份）。此前这张表
/// 混进了一整批 VS Code 的名（`shellscript`/`bash`/`toml`/`ini`/`properties`），
/// 内置包里根本没有这些名字 ⇒ bash/Makefile/TOML/Haskell/Lisp/Clojure/MATLAB/
/// LaTeX/ASP/AppleScript 全落到 `_ => "//"` 那一支——也就是往 `#` 系与 `--` 系
/// 语言里插 `//`。前缀取值按内置包 metadata 里的 `TM_COMMENT_START` 对照过：
/// C/C++/C#/D/Go/Java/JS/Groovy 是 `// `，**CSS 只有 `/* */`**，dosbatch 是
/// `rem `/`:: `，Erlang 是 `% `，Haskell 是 `-- `，Clojure/Lisp 是 `; `，ASP 是 `' `。
///
/// 取值四档，顺序即优先级（①②是**做过的决定**，压过③这份内置数据）：
/// ① `NO_LINE_COMMENT` 否决 ⇒ 一个字都不写；② `COMMENT_PREFIX_TABLE`；
/// ③ 内置 metadata 的 `line_comment`（去尾随空格）；④ 兜底 `//`。
/// （这两张表是本模块私有项，所以这里不用文档链接——链了会撞
/// `rustdoc::private_intra_doc_links`，那是本仓第 4 次踩这一族。）
pub fn line_comment_prefix(syntax_name: Option<&str>) -> Option<&'static str> {
    let Some(name) = syntax_name else {
        // 未识别语言＝纯文本路径：沿用「按 `//` 处理」的既有口径
        return Some("//");
    };
    // ① 这些语法只有块注释（或干脆没有注释），硬给一个行前缀就是往文件里写无效字符
    if NO_LINE_COMMENT.contains(&name) {
        return None;
    }
    // ② 手写表：逐条精确（大小写不敏感）命中。⚠️ 它**压过**下面那档内置数据——
    // 表里每条都是做过的决定（`Batch File` 明知内置给 `rem ` 仍选 `::`），
    // 顺序换过来等于把记档的取舍静默推回去；这一格由 `p450_line_comment_prefix_uses_real_syntax_names`
    // 和 `p456_handwritten_...` 两道闸一起盯着（探针量过：换序时两条同时红）。
    for (needle, prefix) in COMMENT_PREFIX_TABLE {
        if name.eq_ignore_ascii_case(needle) {
            return Some(prefix);
        }
    }
    // ③ 表外先问内置数据，这才是不猜的那一档
    if let Some(prefix) = metadata_line_comment(name) {
        return Some(prefix);
    }
    // ④ 表外、且内置也没给答案的（含"HTML (ASP)"、"Java Server Page (JSP)"这类带括注
    // 的嵌入门——归谁注释本就有歧义，不为它们编一个前缀）沿用既有的 `//` 默认
    Some("//")
}

/// 没有**行**注释的语法名（Ctrl+Q 在这类页面上一个字都不动）。
///
/// 两类：① 只有块注释（CSS/HTML/XML 的 `/* */`、`<!-- -->`）；② 根本不是代码
/// （Markdown 的 `#` 是标题、Plain Text 与 Log 没有注释概念、JSON 连块注释都没有）。
/// 第 315 轮 C6 现量的 Markdown 那一格就是这一支，当时只有它一个人在名单上。
const NO_LINE_COMMENT: &[&str] = &[
    "Markdown",
    "MultiMarkdown",
    "Plain Text",
    "Editpad Log",
    "JSON",
    "CSS",
    "HTML",
    "XML",
    "reStructuredText",
    "Diff",
    "JavaDoc",
    "LaTeX Log",
    "Make Output",
    "Cargo Build Results",
    "Regular Expression",
    "Regular Expressions (Javascript)",
    "Regular Expressions (Python)",
];

/// 行注释前缀表：键为 syntect 真实语法名（大小写不敏感比较）。
const COMMENT_PREFIX_TABLE: &[(&str, &str)] = &[
    ("Python", "#"),
    ("Ruby", "#"),
    ("Ruby on Rails", "#"),
    ("Bourne Again Shell (bash)", "#"),
    ("Shell-Unix-Generic", "#"),
    ("YAML", "#"),
    ("Editpad TOML", "#"),
    ("Editpad Dockerfile", "#"),
    ("Editpad PowerShell", "#"),
    ("Makefile", "#"),
    ("Perl", "#"),
    ("R", "#"),
    ("R Console", "#"),
    ("Tcl", "#"),
    ("Java Properties", "#"),
    ("SQL", "--"),
    ("SQL (Rails)", "--"),
    ("Lua", "--"),
    ("Haskell", "--"),
    ("Literate Haskell", "--"),
    ("AppleScript", "--"),
    ("Lisp", ";"),
    ("Clojure", ";"),
    ("Erlang", "%"),
    ("MATLAB", "%"),
    ("LaTeX", "%"),
    ("TeX", "%"),
    ("Rd (R Documentation)", "%"),
    ("BibTeX", "%"),
    ("ASP", "'"),
    ("Batch File", "::"),
    // `//` 系的头名。Java 从下面的兜底分支也能拿到 `//`（值是对的），但那是「对得很
    // 巧合」：兜底一旦改口径（比如未知语法改成拒写），Java 的 Ctrl+Q 会静默变掉。
    // 显式一格＋用例里的**结构断言**（表里有 "Java" 这行）才盯得住。
    ("Java", "//"),
];

/// 没有**块**注释、或"插出去就是坏代码"的语法名（这一条与 [`NO_LINE_COMMENT`] 是
/// 两张表，不共用——理由不同：那边管"这门语法有没有行注释"，这边管
/// "成对标记插在这个位置上是否合法"）。
///
/// 三格都是**现量**出来的（内置包 39 门带 `block_comment`，逐条看过取值）：
/// * `JSON`／`JavaDoc` 之类里 JSON 那一格：内置给 `/* */`，而严格 JSON 根本没有注释，
///   插进去文件就解析不动（与行注释那张表里同一格理由）。
/// * `Ruby`／`Ruby on Rails`：内置给 `=begin` / `=end`，而这一对**必须顶格**才是注释。
///   本动作把开标记插在"首个非空白字符之前"＝缩进之后，缩进过的 `=begin` 是坏代码。
const NO_BLOCK_COMMENT: &[&str] = &["JSON", "Ruby", "Ruby on Rails"];

/// 块注释手写表：只登记内置 metadata **给不出**的那几格——我们自嵌的语法走
/// `.sublime-syntax` 的 YAML 加载器，它不读 metadata（数据住在 `.tmPreferences`，
/// 且 `LoadMetadata` 是 `pub(crate)`）⇒ 不登记就永远没有块注释。
///
/// ⚠️ 这一行是**PowerShell 语言本身**的形状（`<# … #>`，与位置无关），不是从内置包
/// 读来的——内置包没有 PowerShell。另外三份内嵌语法（Log/TOML/Dockerfile）没有
/// 块注释这个东西，所以**故意不登记**：给日志插一对标记只是把噪声变多。
const BLOCK_COMMENT_TABLE: &[(&str, &str, &str)] = &[("Editpad PowerShell", "<#", "#>")];

/// 语法名 → 块注释成对标记（`(开, 闭)`）。`None`＝这门语法不该被插块注释。
///
/// 取值四档，与 [`line_comment_prefix`] 同构、**顺序即优先级**（①②是做过的决定）：
/// ① `NO_BLOCK_COMMENT` 否决；② `BLOCK_COMMENT_TABLE`；③ 内置 metadata 的
/// `block_comment`；④ 都没有 ⇒ `None`（动作层给一句状态栏，正文一个字不动）。
/// （那两张表是本模块私有项，所以这里不用文档链接——公开项文档链私有项会撞
/// `rustdoc::private_intra_doc_links`，本仓第 5 次踩这一族。）
///
/// 第 ③ 档还带一条**形状否决**：标记里含换行的（实测只有 MATLAB——`%{\n` 与 `\n%}`，
/// 那两个标记必须各自独占一行）一律当没有。本动作只会把开标记插在正文前、
/// 闭标记接在行尾，那种形状插出去是坏代码，宁可不写。
pub fn block_comment_delims(syntax_name: Option<&str>) -> Option<(&'static str, &'static str)> {
    let name = syntax_name?;
    // ① 否决
    if NO_BLOCK_COMMENT.contains(&name) {
        return None;
    }
    // ② 手写表（只管内置包给不出的那几格）
    if let Some((open, close)) = BLOCK_COMMENT_TABLE
        .iter()
        .find(|(needle, _, _)| needle.eq_ignore_ascii_case(name))
        .map(|(_, open, close)| (*open, *close))
    {
        return Some((open, close));
    }
    // ③ 内置 metadata。⚠️ 不走 `ScopedMetadata::block_comment()`：那个方法的返回值
    // 按 `&self` 推生命周期，拿不到 `'static`（同一族在 `metadata_line_comment` 里
    // 撞过 E0515），所以这里直接读公开字段。取法与那个方法逐字一致：按匹配顺序取第一个有值的。
    let ss = syntax_set();
    let syntax = ss.find_syntax_by_name(name)?;
    let scoped = ss
        .metadata()
        .metadata_for_scope(std::slice::from_ref(&syntax.scope));
    let (open, close) = scoped.items.iter().find_map(|(_, set)| {
        set.items
            .block_comment
            .as_ref()
            .map(|(o, c)| (o.as_str(), c.as_str()))
    })?;
    if open.contains('\n') || close.contains('\n') {
        return None;
    }
    if open.is_empty() || close.is_empty() {
        return None;
    }
    Some((open, close))
}

/// 围栏**专用**的补充别名：GFM 里常见的写法既不是内置扩展名、也不是内置语法名。
///
/// 只给围栏，不给扩展名——`shell` 当文件扩展名时不该被认成 bash（那是另一种猜），
/// 而围栏里的 `shell` 是作者亲手写下的。`console`/`text` 刻意不登记：前者在 GFM
/// 里既指 shell 会话也指浏览器控制台，家族不确定；后者无论给 Plain Text 还是不给
/// 都是素色，不值得为它领一份着色额度。
const FENCE_ALIAS: &[(&str, &str)] = &[
    ("shell", "Bourne Again Shell (bash)"),
    ("docker", "Editpad Dockerfile"),
    // GFM 围栏习惯写全称（`ps1` 走的是扩展名那一层，已经通）
    ("powershell", "Editpad PowerShell"),
    // 带版本号那一形：`py3` 恰好是 Python 内置声明的扩展名所以通，而 `python3`/`python2`
    // 既不是扩展名、语法名里也没有它（现量＝改前两格都是 None，整块素色）。
    ("python3", "Python"),
    ("python2", "Python"),
];

/// 围栏语言串 → 语法名（Markdown 代码块上色用）。
///
/// 认法三层，**前两层与文件路径共用同一张 core 表**：先 `syntax_for_extension`
/// （内置扩展索引 + 纠正表 + 别名表），再 `find_syntax_by_token`（先扩展名、再
/// 大小写不敏感的语法名），最后围栏专用别名。
/// 此前预览侧自己抄了一套「扩展名 + 首字母大写的名」，两套查表 ⇒
/// 别名表里那批（toml/ini/log/dockerfile）在围栏里全走不到，`shell` 这类真名
/// 因为大小写敏感也永远对不上 ⇒ 那些块整块素色。
/// 不嗅探内容——围栏里的语言是作者写明的，猜错比不猜更误导。
pub fn resolve_fence_language(token: &str) -> Option<String> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if let Some(name) = syntax_for_extension(token) {
        return Some(name);
    }
    if let Some(syntax) = syntax_set().find_syntax_by_token(token) {
        return Some(syntax.name.clone());
    }
    FENCE_ALIAS
        .iter()
        .find(|(needle, _)| needle.eq_ignore_ascii_case(token))
        .map(|(_, name)| name.to_string())
}

/// 推进一行状态：解析并驱动高亮状态（丢弃着色结果）。
fn advance(
    parse: &mut ParseState,
    highlight: &mut HighlightState,
    line: &str,
    ss: &SyntaxSet,
    highlighter: &Highlighter,
) {
    let ops = parse.parse_line(line, ss).unwrap_or_default();
    for _ in HighlightIterator::new(highlight, &ops[..], line, highlighter) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_extension_yields_none() {
        assert!(LazyHighlighter::new("不存在的扩展名").is_none());
        assert!(LazyHighlighter::new("rs").is_some());
    }

    #[test]
    fn rust_line_is_split_into_multiple_colors() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let runs = hl.styled_line(0, "fn main() { let x = 1; }", usize::MAX, &mut |_| {
            String::new()
        });
        assert!(runs.len() >= 3, "关键字与标识符应分色，实际 {runs:?}");
        assert_eq!(runs.first().unwrap().start_col, 0);
        for pair in runs.windows(2) {
            assert_eq!(pair[0].end_col, pair[1].start_col);
        }
        assert_eq!(
            runs.last().unwrap().end_col,
            "fn main() { let x = 1; }".chars().count()
        );
    }

    #[test]
    fn dark_mode_switch_rebuilds_highlighter_with_new_colors() {
        // 主题切换必须整体重建：明暗两档配色不同、代次换新（在途补建
        // 结果作废）、旧主题的解析状态与行缓存不得复用
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        assert!(!hl.is_dark());
        let line = "fn main() { let x = 1; }";
        let light = hl.styled_line(0, line, usize::MAX, &mut |_| String::new());
        let light_gen = hl.generation();

        hl.set_dark_mode(true);
        assert!(hl.is_dark(), "明暗档应翻转");
        assert_ne!(hl.generation(), light_gen, "重建必须换新代次");
        assert!(hl.line_cache.is_empty(), "旧主题的行缓存不得跨主题复用");
        let dark = hl.styled_line(0, line, usize::MAX, &mut |_| String::new());
        assert!(
            light
                .iter()
                .zip(dark.iter())
                .any(|(a, b)| a.color != b.color),
            "明暗两档的 token 配色应有差异，light={light:?} dark={dark:?}"
        );

        // 同档切换是 no-op：不换代次
        let gen = hl.generation();
        hl.set_dark_mode(true);
        assert_eq!(hl.generation(), gen);
    }

    #[test]
    fn comment_state_carries_to_next_line() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let line0 = hl.styled_line(0, "/* 块注释开始", usize::MAX, &mut |_| String::new());
        let mut served: Vec<usize> = Vec::new();
        let line1 = hl.styled_line(1, "仍在注释 */ let x;", usize::MAX, &mut |i| {
            served.push(i);
            String::new()
        });

        assert!(!line0.is_empty());
        assert_eq!(line0[0].color, line1[0].color, "第 1 行开头应延续注释配色");
        assert!(
            line1.len() >= 2,
            "注释结束后应有不同色的代码段，实际 {line1:?}"
        );
        assert!(served.is_empty(), "第 0 行已有缓存，不应回索取中间行文本");
    }

    #[test]
    fn invalidate_from_truncates_state() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let _ = hl.styled_line(300, "let a;", usize::MAX, &mut |i| {
            format!("let filler{i} = {i};")
        });
        assert!(!hl.line_cache.is_empty());

        hl.invalidate_from(150);
        assert!(hl.line_cache.iter().all(|(k, _)| *k < 150));

        let runs = hl.styled_line(160, "let b;", usize::MAX, &mut |i| {
            format!("let f{i} = {i};")
        });
        assert!(!runs.is_empty());
    }

    // ---------- P289：单行编辑后接回检查点尾巴 ----------

    /// 铺满 `lines` 行的 rust 文档（每行都是独立的 `let` 语句 ⇒ 行语法上下文
    /// 与相邻行无关，适合当"改动不波及下游"的正例夹具）。
    fn paved(lines: usize) -> LazyHighlighter {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let mut text_of = |i: usize| format!("let v{i} = {i};");
        hl.advance_checkpoints(lines / STRIDE + 2, lines, &mut text_of);
        hl
    }

    /// 编辑后的文档：第 5 行换成一条完整 `let`（语法上下文与原来一致）。
    fn edited_let(i: usize) -> String {
        if i == 5 {
            "let changed = 42;".to_string()
        } else {
            format!("let v{i} = {i};")
        }
    }

    /// 编辑后的文档：第 5 行**打开一个不闭合的块注释**（上下文延伸到后面的行）。
    fn edited_open_comment(i: usize) -> String {
        if i == 5 {
            "let x = 1; /* 未闭合".to_string()
        } else {
            format!("let v{i} = {i};")
        }
    }

    /// 正例：单行改动（不改变语法上下文）之后，申报路径应当
    /// ① 用**更少的行解析次数**重建远端颜色，且 ② 结果与保守路径、与"从零解析"
    /// 的基准逐格相同。
    #[test]
    fn single_line_edit_splices_checkpoints_without_changing_colors() {
        let lines = 600usize;
        let probes: Vec<usize> = (500..508).collect();
        let text_of = edited_let;
        // 基准：全新的 highlighter（从未建过检查点），逐行现算
        let mut fresh = LazyHighlighter::new("rs").expect("rust 语法存在");
        let truth: Vec<_> = probes
            .iter()
            .map(|&i| {
                let t = text_of(i);
                let mut f = text_of;
                fresh.styled_line(i, &t, lines, &mut f)
            })
            .collect();

        let mut conservative = paved(lines);
        conservative.invalidate_from(5);
        let mut calls_conservative = 0usize;
        let got_conservative: Vec<_> = probes
            .iter()
            .map(|&i| {
                let t = text_of(i);
                conservative.styled_line(i, &t, lines, &mut |k| {
                    calls_conservative += 1;
                    text_of(k)
                })
            })
            .collect();

        let mut declared = paved(lines);
        declared.invalidate_from_single_line(5, lines);
        let mut calls_declared = 0usize;
        let got_declared: Vec<_> = probes
            .iter()
            .map(|&i| {
                let t = text_of(i);
                declared.styled_line(i, &t, lines, &mut |k| {
                    calls_declared += 1;
                    text_of(k)
                })
            })
            .collect();

        assert_eq!(
            got_declared, got_conservative,
            "接回检查点尾巴改变了远端颜色（申报路径必须与保守路径逐格相同）"
        );
        assert_eq!(
            got_conservative, truth,
            "夹具失效：保守路径本身就不等于从零解析的基准，比了个错的参照"
        );
        assert!(
            calls_declared * 2 < calls_conservative,
            "申报路径没省下重铺：解析 {calls_declared} 行，保守路径 {calls_conservative} 行"
        );
        let full = paved(lines).checkpoints_len();
        assert_eq!(
            declared.checkpoints_len(),
            full,
            "尾巴应整段接回（档数回到铺满时的 {full}），实际 {}",
            declared.checkpoints_len()
        );
        assert!(
            conservative.checkpoints_len() < full,
            "夹具自证：保守路径只为 probes 建到 {},本就该少于铺满的 {full}",
            conservative.checkpoints_len()
        );
    }

    /// 反例（防"过度保留"）：第 5 行改成**跨行未闭合注释**，语法上下文延伸到
    /// 后面的行 ⇒ 接回判据必须判假，远端颜色必须与"全新解析"一致。
    #[test]
    fn context_changing_single_line_edit_never_reuses_stale_tail() {
        let lines = 600usize;
        let probes: Vec<usize> = (500..508).collect();
        let text_of = edited_open_comment;
        let mut fresh = LazyHighlighter::new("rs").expect("rust 语法存在");
        let truth: Vec<_> = probes
            .iter()
            .map(|&i| {
                let t = text_of(i);
                let mut f = text_of;
                fresh.styled_line(i, &t, lines, &mut f)
            })
            .collect();

        let mut declared = paved(lines);
        declared.invalidate_from_single_line(5, lines);
        let got: Vec<_> = probes
            .iter()
            .map(|&i| {
                let t = text_of(i);
                let mut f = text_of;
                declared.styled_line(i, &t, lines, &mut f)
            })
            .collect();
        for (slot, &i) in probes.iter().enumerate() {
            assert_eq!(
                got[slot], truth[slot],
                "第 {i} 行颜色与全新解析不一致（陈尾被接回）"
            );
        }
        // 夹具自证：这组改动确实改变了远端颜色，否则"没接回"也照样绿
        let mut untouched = paved(lines);
        let before: Vec<_> = probes
            .iter()
            .map(|&i| {
                let t = format!("let v{i} = {i};");
                let plain = |k: usize| format!("let v{k} = {k};");
                let mut f = plain;
                untouched.styled_line(i, &t, lines, &mut f)
            })
            .collect();
        assert_ne!(
            before, truth,
            "夹具失效：把第 5 行改成未闭合注释后远端颜色竟没变 ⇒ 这条反例什么都没测"
        );
    }

    // ---------- P161：着色片段产物缓存 ----------

    #[test]
    fn styled_line_caches_runs_and_reuses_on_hit() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let line = "fn main() { let x = 1; }";
        let first = hl.styled_line(0, line, usize::MAX, &mut |_| String::new());
        assert!(!hl.runs_cache.is_empty(), "产物应随状态同批入缓存");

        let mut text_of_calls = 0;
        let second = hl.styled_line(0, line, usize::MAX, &mut |_| {
            text_of_calls += 1;
            String::new()
        });
        assert_eq!(first, second, "命中缓存应返回完全相同的片段");
        assert_eq!(text_of_calls, 0, "命中路径不得触碰 text_of");
    }

    #[test]
    fn invalidate_from_truncates_runs_cache() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let _ = hl.styled_line(300, "let a;", usize::MAX, &mut |i| {
            format!("let f{i} = {i};")
        });
        assert!(!hl.runs_cache.is_empty());

        hl.invalidate_from(150);
        assert!(
            hl.runs_cache.iter().all(|(k, _)| *k < 150),
            "编辑行（含）之后的产物必须作废，残留 {:?}",
            hl.runs_cache.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn runs_cache_hit_requires_matching_content() {
        // 内容哈希防御：绕过失效汇点直接换文本查询，命中必须被判假、
        // 重算并覆盖旧条目（保险丝，正常路径编辑必经 invalidate_from）
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let _ = hl.styled_line(0, "fn main() {}", usize::MAX, &mut |_| String::new());
        let cached_len = hl.runs_cache[&0].1.len();

        let changed = hl.styled_line(0, "/* fn main() {} */", usize::MAX, &mut |_| String::new());
        let entry = &hl.runs_cache[&0];
        assert_eq!(entry.1, changed, "覆盖后的条目应是新文本的产物");
        assert_ne!(entry.1.len(), cached_len, "新文本配色应与旧文本不同");
    }

    #[test]
    fn approx_path_caches_runs_and_clears_on_invalidate() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        // 越过内联预算走近似路径（app 层 styled_line_limited 返回 None 的场景）
        let first = hl.styled_line_approx(300, 300, "let a;", usize::MAX, &mut |i| {
            format!("let f{i} = {i};")
        });
        assert!(!hl.approx_runs_cache.is_empty(), "近似产物应入缓存");

        let second = hl.styled_line_approx(300, 0, "let a;", usize::MAX, &mut |_| {
            panic!("命中近似缓存不应重算")
        });
        assert_eq!(first, second);

        hl.invalidate_from(0);
        assert!(hl.approx_runs_cache.is_empty(), "编辑必须整体清空近似产物");
    }

    // ---------- P23：文末不对齐档位时补建不得越界 ----------

    #[test]
    fn jump_to_last_line_of_unaligned_document_does_not_panic() {
        // 行数刻意取非 STRIDE 整倍数（300 = 2×128 + 44）：旧实现补建
        // 第 2 个档位时会拿 256..384 的行号去问文本，越界 panic。
        for total in [129usize, 255, 300, 1000] {
            let last = total - 1;
            let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
            let mut asked_max = 0usize;
            let runs = hl.styled_line(last, "let tail = 1;", total, &mut |i| {
                asked_max = asked_max.max(i);
                format!("let filler{i} = {i};")
            });
            assert!(!runs.is_empty(), "total={total} 文末行应有正常配色");
            assert!(
                asked_max < total,
                "total={total} 闭包只该被问有效行号，最大被问到 {asked_max}"
            );
        }
    }

    #[test]
    fn padded_tail_checkpoints_do_not_leak_into_grown_document() {
        // 先在小文档上跳到末行（产生垫付空行的尾部检查点），
        // 再模拟文档增长：invalidate_from 截断后新行配色仍正确延续
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let _ = hl.styled_line(200, "let a = 1;", 201, &mut |i| format!("let f{i} = {i};"));

        // 文档长到 400 行，用户在第 350 行编辑 → 从 350 起失效
        hl.invalidate_from(350);
        let runs = hl.styled_line(360, "/* 尾部注释", 401, &mut |i| {
            if i == 359 {
                "/* 头部注释".to_owned()
            } else {
                format!("let g{i} = {i};")
            }
        });
        assert_eq!(
            runs.first().unwrap().color,
            hl_comment_color(&mut hl, 361),
            "增长后注释配色必须跨行延续（垫付检查点不得残留）"
        );
    }

    /// 辅助：单独解析下一行取首段颜色，验证状态连续性。
    fn hl_comment_color(hl: &mut LazyHighlighter, line: usize) -> [f32; 4] {
        let runs = hl.styled_line(line, "仍在注释 */", usize::MAX, &mut |_| String::new());
        runs.first().unwrap().color
    }

    // ---------- P12：有限补建 + 后台分批 ----------

    #[test]
    fn strides_missing_drives_limited_degrade_contract() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let filler = &mut |i: usize| format!("let v{i} = {i};");

        // 初始只有检查点 [0]：第 100 行落在 [0,128) 内已覆盖 → 缺 0 档
        assert_eq!(hl.strides_missing(100), 0);
        // 第 200 行需要检查点 [1] → 缺 1 档，恰在预算内：内联现算成功
        assert_eq!(hl.strides_missing(200), 1);
        let runs = hl
            .styled_line_limited(
                200,
                "let x = 1;",
                600,
                LazyHighlighter::MAX_INLINE_STRIDES,
                filler,
            )
            .expect("缺 1 档属于预算内，必须内联现算");
        assert!(!runs.is_empty());

        // 第 500 行需 4 个档位、现有 2 个 → 缺 2 超预算 → 拒绝内联
        assert_eq!(hl.strides_missing(500), 2);
        assert!(
            hl.styled_line_limited(
                500,
                "let y = 2;",
                600,
                LazyHighlighter::MAX_INLINE_STRIDES,
                filler
            )
            .is_none(),
            "超预算必须返回 None（降级），不得在调用线程大段补建"
        );
    }

    #[test]
    fn advance_checkpoints_builds_full_strides_and_stops_at_document_edge() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        // 300 行（P147 检查点覆盖约定：k 覆盖 [(k-1)*STRIDE, k*STRIDE)）：
        // 完整档位为 [0,128) 与 [128,256) 两个；起点 256 的档位越界
        // （256+128=384 > 300）不得建
        let total = 300usize;
        let built = hl.advance_checkpoints(10, total, &mut |i| format!("let f{i} = {i};"));
        assert_eq!(built, 2, "只应建完整档位，实际建了 {built}");
        assert!(
            !hl.needs_background_pave(total),
            "残余不足一档时应判定后台无活可干"
        );
        assert!(hl.phantom_from.is_none(), "后台推进绝不产生垫付空行");

        // 再推进无活可干
        assert_eq!(
            hl.advance_checkpoints(10, total, &mut |i| format!("{i}")),
            0
        );

        // 残余档位在预算内直接可取（末行走同步路径 ≤1 档），且不 panic
        let runs = hl
            .styled_line_limited(
                total - 1,
                "let tail = 1;",
                total,
                LazyHighlighter::MAX_INLINE_STRIDES,
                &mut |i| format!("let f{i} = {i};"),
            )
            .expect("残余不足预算时末行不应再要求降级");
        assert!(!runs.is_empty());
    }

    #[test]
    fn cold_jump_matches_sequential_walk_across_strides() {
        // P147 回归（跨档位 oracle）：检查点构建起点曾差一整档——冷启动
        // 直接取跨档行时，第 0..128 行从未进入状态机，跨 128 行未闭合的
        // 文档字符串状态全丢。冷跳转与逐行顺序走线必须产出同一配色。
        let total = 400usize;
        let lines: Vec<String> = (0..total)
            .map(|i| match i {
                2 => "s = '''".to_owned(),
                350 => "'''".to_owned(),
                _ => format!("padding line {i}"),
            })
            .collect();
        let text_of = &mut |i: usize| lines[i].clone();

        // 冷跳转：一次直达第 250 行（跨越第 2 行开启、第 350 行才闭合的字符串）
        let mut cold = LazyHighlighter::new("py").expect("python 语法存在");
        let cold_runs = cold.styled_line(250, &lines[250], total, text_of);

        // 顺序走线：从第 0 行逐行推进到第 250 行
        let mut warm = LazyHighlighter::new("py").expect("python 语法存在");
        for (i, line) in lines.iter().enumerate().take(250) {
            warm.styled_line(i, line, total, text_of);
        }
        let warm_runs = warm.styled_line(250, &lines[250], total, text_of);

        assert_eq!(
            cold_runs, warm_runs,
            "冷跳转与顺序走线在第 250 行必须产出同一配色（跨档字符串状态不得丢失）"
        );
    }

    #[test]
    fn styled_line_result_identical_whether_paved_inline_or_in_background() {
        // 同一目标行的配色：同步全量补建 vs 后台分批铺满后取用，必须一致
        let total = 700usize;
        let text_of = |i: usize| format!("fn f{i}(x: f64) -> f64 {{ x /* 注释 */ }}");

        let mut sync_hl = LazyHighlighter::new("rs").unwrap();
        let sync_runs = sync_hl.styled_line(total - 1, "let a = 1;", total, &mut |i| text_of(i));

        let mut bg_hl = LazyHighlighter::new("rs").unwrap();
        while bg_hl.advance_checkpoints(2, total, &mut |i| text_of(i)) > 0 {}
        let bg_runs = bg_hl.styled_line(total - 1, "let a = 1;", total, &mut |i| text_of(i));

        assert_eq!(
            sync_runs, bg_runs,
            "后台分批铺建的检查点必须产出与同步路径相同的配色"
        );
    }

    #[test]
    fn generation_bumps_on_invalidate_only_and_is_globally_monotonic() {
        let mut hl = LazyHighlighter::new("rs").unwrap();
        let g0 = hl.generation();
        let _ = hl.styled_line(10, "let a;", usize::MAX, &mut |i| format!("{i}"));
        let built = hl.advance_checkpoints(1, usize::MAX, &mut |i| format!("{i}"));
        assert_eq!(built, 1);
        assert_eq!(hl.generation(), g0, "读取/补建都不是失效，不得换代");

        hl.invalidate_from(5);
        assert!(hl.generation() > g0, "编辑失效必须换代（在途结果据此丢弃）");

        // 全局计数器：新实例不与旧实例重号（换语言/换文档场景的正确性前提）
        let fresh = LazyHighlighter::new("rs").unwrap();
        assert!(fresh.generation() > hl.generation(), "代次跨实例单调递增");
    }

    // ---------- P22 第一批：别名层 + 内嵌语法 + 嗅探 ----------

    #[test]
    fn builtin_extensions_win_before_alias_table() {
        // 内建索引命中：直接给规范语法名
        // ⚠️ 2026-10-17 现量修过这一组的名单：`md`/`markdown`/`mk`/`txt` 原本写在这一侧
        // 的「别名表兜底」组里，其实内置包自己就声明了它们（断言只比最终值，所以两层
        // 都能绿——标签是错的）。哪一层在干活由
        // `p454_no_alias_is_shadowed_with_a_conflicting_target` 钉。
        for (ext, name) in [
            ("rs", "Rust"),
            ("py", "Python"),
            ("json", "JSON"),
            ("yml", "YAML"),
            ("md", "Markdown"),
            ("markdown", "Markdown"),
            ("mk", "Makefile"),
            ("txt", "Plain Text"),
        ] {
            assert_eq!(syntax_for_extension(ext).as_deref(), Some(name), "{ext}");
        }
        // 别名表兜底（内置索引查不到，这一层真在干活）
        for (ext, name) in [
            ("log", "Editpad Log"),
            ("toml", "Editpad TOML"),
            ("ini", "Editpad TOML"),
            ("cfg", "Editpad TOML"),
            ("conf", "Editpad TOML"),
        ] {
            assert_eq!(syntax_for_extension(ext).as_deref(), Some(name), "{ext}");
        }
        // 完全未知 → None（交由嗅探）
        assert_eq!(syntax_for_extension("xyzzy"), None);
        // 大小写与前置点归一
        assert_eq!(syntax_for_extension(".RS").as_deref(), Some("Rust"));
    }

    #[test]
    fn embedded_log_and_toml_syntaxes_are_registered_and_color_levels() {
        let set = syntax_set();
        assert!(set.find_syntax_by_name("Editpad Log").is_some());
        assert!(set.find_syntax_by_name("Editpad TOML").is_some());

        // Log：ERROR 行与 INFO 行的首段颜色必须可区分（级别分色的验收口径）
        let mut log_hl = LazyHighlighter::new_by_name("Editpad Log").expect("Log 语法存在");
        let error_runs = log_hl.styled_line(0, "[2026-08-24 10:00:00] ERROR boom", 1, &mut |_| {
            String::new()
        });
        let info_runs = log_hl.styled_line(1, "[2026-08-24 10:00:01] INFO fine", 1, &mut |_| {
            String::new()
        });
        assert!(!error_runs.is_empty() && !info_runs.is_empty());
        // 级别分色的验收口径：两行全部着色段的颜色序列必须不同
        // （ERROR 行含 invalid 红色系，INFO 行只有 string/numeric 系）
        let err_colors: Vec<_> = error_runs.iter().map(|r| r.color).collect();
        let info_colors: Vec<_> = info_runs.iter().map(|r| r.color).collect();
        assert_ne!(
            err_colors, info_colors,
            "ERROR 与 INFO 行应呈现不同配色（级别词分色）"
        );

        // TOML：注释/节名/字符串至少产出多段配色
        let mut toml_hl = LazyHighlighter::new_by_name("Editpad TOML").expect("TOML 语法存在");
        let runs = toml_hl.styled_line(0, "# 注释\n[section]\nkey = \"value\"", 3, &mut |_| {
            String::new()
        });
        assert!(runs.len() >= 2, "TOML 应产出分段配色");
    }

    #[test]
    fn sniffing_covers_shebang_xml_json_yaml_and_convention_names() {
        // shebang 各解释器（名字以默认包实名为准）
        for (sample, expected) in [
            ("#!/bin/bash\nset -e", "Bourne Again Shell (bash)"),
            ("#! /usr/bin/env python3\nprint(1)", "Python"),
            ("#!/usr/bin/perl -w\n", "Perl"),
            ("#!/usr/bin/ruby\n", "Ruby"),
            ("#!C:\\tools\\node.exe\n", "JavaScript"),
        ] {
            assert_eq!(
                sniff_language(sample, None).as_deref(),
                Some(expected),
                "{sample}"
            );
        }
        // 未识别的 shebang → None
        assert_eq!(sniff_language("#!/opt/weird/run", None), None);

        // XML / JSON / YAML
        assert_eq!(
            sniff_language("<?xml version=\"1.0\"?>\n<root/>", None).as_deref(),
            Some("XML")
        );
        assert_eq!(
            sniff_language("{\"a\": [1, 2], \"b\": \"中文\"}", None).as_deref(),
            Some("JSON")
        );
        assert_eq!(
            sniff_language("[{\"k\": 1}]", None).as_deref(),
            Some("JSON")
        );
        assert_eq!(
            sniff_language("---\ntitle: x\n", None).as_deref(),
            Some("YAML")
        );

        // 约定文件名优先且大小写不敏感
        assert_eq!(
            sniff_language("", Some("DockerFile")).as_deref(),
            Some("Editpad Dockerfile")
        );
        assert_eq!(
            sniff_language("", Some("Makefile")).as_deref(),
            Some("Makefile")
        );

        // 普通无扩展名内容 → None
        assert_eq!(sniff_language("just some words\n", None), None);
    }

    /// 内容嗅探只读样本前 4KB。切点落在多字节字符中间时必须回退到前一个
    /// 字符边界，不能把整份样本当成 head（否则 4KB 之后才出现的引号/冒号
    /// 会被 JSON 启发误读，且结果取决于切点是否正好压中字符边界）。
    #[test]
    fn sniffing_caps_the_sample_before_a_multibyte_character() {
        let mut sample = String::from("[\n");
        while sample.len() < 4096 {
            sample.push('中');
        }
        assert!(
            !sample.is_char_boundary(4096),
            "夹具自证：4096 必须落在多字节字符内部"
        );
        sample.push_str("\"x\": 1");
        assert_eq!(
            sniff_language(&sample, None),
            None,
            "4KB 之后的 JSON 标记不得进入嗅探范围"
        );
    }

    #[test]
    fn resolve_language_prefers_extension_then_sniff_fallback() {
        use std::path::Path;

        // 扩展名命中即返回，不再嗅探（.log 内容是 JSON 也按 Log 处理——扩展名可信）
        let p = Path::new("logs/app.log");
        assert_eq!(
            resolve_language(Some(p), "{\"level\": 1}").as_deref(),
            Some("Editpad Log")
        );

        // 无扩展名 + shebang → 嗅探接管
        let p = Path::new("build");
        assert_eq!(
            resolve_language(Some(p), "#!/bin/sh\necho hi").as_deref(),
            Some("Bourne Again Shell (bash)")
        );

        // 有扩展名但完全未知 → 嗅探仍有机会（约定文件名场景之外的内容嗅探）
        let p = Path::new("artifact.xyzzy");
        assert_eq!(resolve_language(Some(p), "plain"), None);
    }

    // ---------- 2026-10-16 档1：内嵌 Dockerfile / 别名扩容 / 归属覆盖 / 首行判据 ----------

    /// 取某一列实际吃到的着色颜色（用于证明 scope 真的被主题上色了）。
    fn color_at(runs: &[StyledRun], col: usize) -> [f32; 4] {
        runs.iter()
            .find(|r| r.start_col <= col && col < r.end_col)
            .unwrap_or_else(|| panic!("列 {col} 没被任何着色片段覆盖: {runs:?}"))
            .color
    }

    #[test]
    fn p450_embedded_dockerfile_resolves_and_splits_colors() {
        // 两层入口都必须指到一个**真实存在**的语法名。此前它们写着 "Dockerfile"，
        // 内置包 75 个语法里没有这门 ⇒ find_syntax_by_name 精确相等返回 None ⇒
        // 「登记了」但一直是纯文本——症状是"功能没坏、Dockerfile 没颜色"。
        assert_eq!(
            syntax_for_extension("dockerfile").as_deref(),
            Some("Editpad Dockerfile")
        );
        assert_eq!(
            sniff_language("", Some("Dockerfile")).as_deref(),
            Some("Editpad Dockerfile")
        );
        assert_eq!(
            LazyHighlighter::new_by_name("Editpad Dockerfile").map(|h| h.syntax_name().to_owned()),
            Some("Editpad Dockerfile".to_owned()),
            "内嵌 YAML 写错时 syntax_set 只 eprintln 后缺席，这一格才是它的守卫"
        );

        // 分色读数：指令(0)/空白(4)/字符串(8)/数字(12) 各拿各的颜色，
        // 空白列是对照——任何 scope 没被主题上色都会在这里露出来。
        let mut hl = LazyHighlighter::new_by_name("Editpad Dockerfile").unwrap();
        let runs = hl.styled_line(0, "COPY x \"y\" 8080", usize::MAX, &mut |_| String::new());
        let blank = color_at(&runs, 4);
        assert_ne!(color_at(&runs, 0), blank, "指令必须与素色不同");
        assert_ne!(color_at(&runs, 8), blank, "字符串必须与素色不同");
        assert_ne!(color_at(&runs, 12), blank, "数字必须与素色不同");
        assert_ne!(color_at(&runs, 0), color_at(&runs, 8), "指令与字符串要分色");
        assert_ne!(
            color_at(&runs, 8),
            color_at(&runs, 12),
            "字符串与数字要分色"
        );
        let comment = hl.styled_line(0, "# note", usize::MAX, &mut |_| String::new());
        assert_eq!(comment.len(), 1, "整行注释＝一段");
        assert_ne!(comment[0].color, blank, "注释必须与素色不同");
    }

    #[test]
    fn p450_mini_syntax_scopes_actually_get_themed_in_both_modes() {
        // 内嵌迷你语法借的是「主题里已经有规则的那几个 scope」。这一格是必须的：
        // 现量发现 `entity.name` 与 `entity.name.type` 在 InspiredGitHub／
        // base16-ocean.dark 里**一条规则都没有** ⇒ TOML 的节名一直拿默认色，
        // 而 README 写着「节名/键/字符串/注释」上色——声称与实现脱节两年。
        for dark in [false, true] {
            let mut toml = LazyHighlighter::new_by_name("Editpad TOML").unwrap();
            toml.set_dark_mode(dark);
            // 控制组：纯标识符行＝正文色
            let body = toml.styled_line(0, "plainword", usize::MAX, &mut |_| String::new());
            let body_color = body[0].color;
            let section = toml.styled_line(1, "[sec]", usize::MAX, &mut |_| String::new());
            assert_eq!(section.len(), 1, "节名＝一整段");
            assert_ne!(
                section[0].color, body_color,
                "dark={dark}：节名没上色（借的 scope 在主题里没有规则）"
            );
            // 字符串与注释同理，两档都得有颜色
            let text = toml.styled_line(2, "k = \"v\"", usize::MAX, &mut |_| String::new());
            let string_color = text
                .iter()
                .find(|r| r.start_col <= 5 && 5 < r.end_col)
                .expect("字符串列没被覆盖")
                .color;
            assert_ne!(string_color, body_color, "dark={dark}：字符串没上色");
        }
    }

    #[test]
    fn p450_jsx_is_not_borrowed_because_js_leaks_state() {
        // 这一格记录**为什么不借**：JS 语法把 `</div>` 里的 `/` 当成正则字面量的起点，
        // 于是它进入 regex/string 状态并**跨行存活**。现量（浅色档）：
        //   `  return <div className="a">hi</div>;` → 从 col 31 起整段串色
        //   下一行 `}`                              → 整行单色，且颜色与字符串相同
        //   再下一行 `const y = 42; // plain tail`  → 前 15 列仍在那一段里
        // 这不是"少一种颜色"，是把对的代码染成错的——所以 tsx/jsx 退回纯文本。
        let mut hl = LazyHighlighter::new_by_name("JavaScript").unwrap();
        let control = hl.styled_line(0, "}", usize::MAX, &mut |_| String::new());
        hl.styled_line(
            1,
            "  return <div className=\"a\">hi</div>;",
            usize::MAX,
            &mut |_| String::new(),
        );
        let after = hl.styled_line(2, "}", usize::MAX, &mut |_| String::new());
        assert_eq!(after.len(), 1, "JSX 之后那一行被当成一整段＝状态泄漏的形状");
        assert_ne!(
            after[0].color, control[0].color,
            "花括号染上了字符串色＝泄漏确实跨了行"
        );
        // 决策本身：这两扩展名不借 JavaScript
        assert_eq!(syntax_for_extension("tsx"), None);
        assert_eq!(syntax_for_extension("jsx"), None);
    }

    #[test]
    fn p450_borrowed_css_and_json_families_do_not_leak_across_lines() {
        // 借道能不能留，判据是「会不会把下一行染错」，不是「看起来像不像」。
        // 两组的形状都现量过：CSS 对 `//` 只是不上色（不给注释色），JSON 语法
        // 反过来**认** `//` 为注释，且行内含不配对引号的注释也不会把下一行拖进去。
        let mut css = LazyHighlighter::new_by_name("CSS").unwrap();
        css.styled_line(
            0,
            ".a { color: red; } // scss line comment",
            usize::MAX,
            &mut |_| String::new(),
        );
        let css_next =
            css.styled_line(1, ".b { color: blue; }", usize::MAX, &mut |_| String::new());
        assert!(css_next.len() >= 3, "下一行仍该分色，实际 {css_next:?}");

        let mut json = LazyHighlighter::new_by_name("JSON").unwrap();
        json.styled_line(
            0,
            "  // it's a note with \"unbalanced quote",
            usize::MAX,
            &mut |_| String::new(),
        );
        let json_next = json.styled_line(1, "  \"b\": 2", usize::MAX, &mut |_| String::new());
        assert!(json_next.len() >= 3, "下一行仍该分色，实际 {json_next:?}");
    }

    #[test]
    fn p453_syntax_override_keys_and_lookup_cover_both_shapes() {
        use std::collections::HashMap;
        use std::path::Path;
        let mut map = HashMap::new();
        map.insert("h".to_owned(), "Rust".to_owned());
        map.insert(".env".to_owned(), "Editpad TOML".to_owned());
        map.insert("dockerfile".to_owned(), "Editpad Dockerfile".to_owned());

        // 写入侧的键：有扩展名记扩展名，没有记整文件名；大小写归一
        assert_eq!(
            syntax_override_write_key(Some(Path::new("src/a.B.h"))).as_deref(),
            Some("h")
        );
        assert_eq!(
            syntax_override_write_key(Some(Path::new("deploy/.env"))).as_deref(),
            Some(".env"),
            "点文件的 extension() 取不到 ⇒ 记整名"
        );
        assert_eq!(
            syntax_override_write_key(Some(Path::new("img/DockerFile"))).as_deref(),
            Some("dockerfile"),
            "无扩展名的约定名也记整名（小写）"
        );
        assert_eq!(syntax_override_write_key(None), None, "未命名页无处可记");

        // 查表侧：整文件名与扩展名两种形状都认（手改 config.toml 的人写哪种都该生效）
        assert_eq!(
            syntax_override_lookup(&map, Some(Path::new("inc/win.h"))).as_deref(),
            Some("Rust")
        );
        assert_eq!(
            syntax_override_lookup(&map, Some(Path::new("deploy/.env"))).as_deref(),
            Some("Editpad TOML")
        );
        assert_eq!(
            syntax_override_lookup(&map, Some(Path::new("DockerFILE"))).as_deref(),
            Some("Editpad Dockerfile")
        );
        assert_eq!(syntax_override_lookup(&map, None), None);
        assert_eq!(
            syntax_override_lookup(&map, Some(Path::new("notes.txt"))),
            None,
            "表里没有这一类 ⇒ 交给自动判定"
        );
        let empty: HashMap<String, String> = HashMap::new();
        assert_eq!(syntax_override_lookup(&empty, Some(Path::new("a.h"))), None);
    }

    #[test]
    fn p453_manual_choice_outranks_the_extension_layer() {
        use std::collections::HashMap;
        use std::path::Path;
        let mut map = HashMap::new();
        // 故意选一个与自动判定**不同**的答案：`.rs` 自动是 Rust，这里指定成 Markdown
        map.insert("rs".to_owned(), "Markdown".to_owned());
        let p = Path::new("src/main.rs");
        assert_eq!(
            resolve_language(Some(p), "fn main() {}").as_deref(),
            Some("Rust")
        );
        assert_eq!(
            resolve_language_with(&map, Some(p), "fn main() {}").as_deref(),
            Some("Markdown"),
            "用户明确选过的东西不许被扩展名推翻，否则那面面板就是摆设"
        );
        // 空表 ⇒ 与自动判定逐字相等（这一格挡住"顺手改了自动那三层"）
        let empty: HashMap<String, String> = HashMap::new();
        assert_eq!(
            resolve_language_with(&empty, Some(p), "fn main() {}"),
            resolve_language(Some(p), "fn main() {}")
        );
        // 表里的名字即使不存在也不该由这一层编造——归一在 settings 侧做（见那边用例）
        let mut bogus = HashMap::new();
        bogus.insert("rs".to_owned(), "不存在的语法".to_owned());
        assert_eq!(
            resolve_language_with(&bogus, Some(p), "fn main() {}").as_deref(),
            Some("不存在的语法"),
            "查表层照实返回；把这种值挡在门外是加载归一那一层的责任"
        );
    }

    #[test]
    fn p452_powershell_mini_syntax_colors_and_never_leaks_to_the_next_line() {
        // 三层入口都指得到它：扩展名、围栏 token、行注释前缀
        for ext in ["ps1", "psm1", "psd1"] {
            assert_eq!(
                syntax_for_extension(ext).as_deref(),
                Some("Editpad PowerShell"),
                "{ext}"
            );
        }
        assert_eq!(
            resolve_fence_language("powershell").as_deref(),
            Some("Editpad PowerShell")
        );
        assert_eq!(
            line_comment_prefix(Some("Editpad PowerShell")),
            Some("#"),
            "PowerShell 的行注释是 #"
        );

        // 分色读数：`Get-Process -Name "x" 42 # tail`
        // cmdlet(0) / 参数(13) / 字符串(19) / 数字(22) / 注释(26)，对照用 21 那个空格
        // （11 那个空格不算对照——参数那条规则把前置空白一起吃进匹配里，
        //   没有字形所以看不出来，但着色片段的边界会盖住它，第一版夹具就踩在这里）
        let mut hl = LazyHighlighter::new_by_name("Editpad PowerShell").unwrap();
        let runs = hl.styled_line(
            0,
            "Get-Process -Name \"x\" 42 # tail",
            usize::MAX,
            &mut |_| String::new(),
        );
        let blank = color_at(&runs, 21);
        for (col, role) in [
            (0, "cmdlet 名"),
            (13, "参数"),
            (19, "字符串"),
            (22, "数字"),
            (26, "注释"),
        ] {
            assert_ne!(color_at(&runs, col), blank, "{role} 没上色");
        }
        assert_ne!(
            color_at(&runs, 0),
            color_at(&runs, 19),
            "cmdlet 与字符串要分色"
        );
        assert_ne!(
            color_at(&runs, 19),
            color_at(&runs, 26),
            "字符串与注释要分色"
        );
        // 不配对引号那一族：迷你语法的规则全都不 push 上下文 ⇒ 结构上不可能跨行，
        // 但这条是靠断言站住的，不是靠注释自证（对照 tsx 那一格——真语法也会跨行漏）。
        hl.styled_line(
            1,
            "  Write-Host \"unbalanced quote",
            usize::MAX,
            &mut |_| String::new(),
        );
        let next = hl.styled_line(2, "$a = 42", usize::MAX, &mut |_| String::new());
        assert!(
            next.len() >= 3,
            "下一行仍该分色，实际 {next:?}＝说明漏了状态"
        );
    }

    #[test]
    fn p450_ext_override_fixes_the_dot_h_tail_win() {
        // 先证明这一格**真的会被判错**：内置索引是 rev() 取表尾，Objective-C
        // 最后声明 h ⇒ 它赢。摘掉 EXT_OVERRIDE 这条判据，下面的断言立刻红。
        assert_eq!(
            syntax_set().find_syntax_by_extension("h").unwrap().name,
            "Objective-C",
            "前置：内置表尾把 .h 判给了 Objective-C"
        );
        assert_eq!(syntax_for_extension("h").as_deref(), Some("C++"));
        assert_eq!(
            syntax_for_extension(".H").as_deref(),
            Some("C++"),
            "大小写归一"
        );
        // 刻意**不**覆盖的那一格：.s 的真实归属（汇编）内置包根本没有，
        // 硬定给 Lisp 或 R 只是换一种错。钉住它，将来改动就得先过这条。
        assert_eq!(syntax_for_extension("s").as_deref(), Some("R"));
    }

    #[test]
    fn p451_available_syntax_names_is_a_sorted_constructible_list() {
        // 「手动指定语言」那一格的数据源。三条契约都得钉住，因为面板条目带的是**下标**：
        let names = available_syntax_names();
        // ① 数量＝内置 75（实测解包 dump 得到的数）+ 本仓内嵌 4（Log/TOML/Dockerfile/PowerShell）
        assert_eq!(names.len(), 79, "语法表规模变了：{names:?}");
        // ② 无重复且按大小写不敏感排序（不排序的话面板顺序会随注入顺序变，
        //    于是「第 N 条」在两帧之间会指向两门不同的语言）
        let mut sorted = names.clone();
        sorted.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });
        assert_eq!(names, sorted, "表必须已排序");
        for pair in names.windows(2) {
            assert_ne!(pair[0], pair[1], "语法名重复会让面板出现两个同名条目");
        }
        // ③ 每个名字都真能构造出高亮器（否则用户选了个"没有任何效果"的语言）
        for name in &names {
            assert!(
                LazyHighlighter::new_by_name(name).is_some(),
                "{name} 在表里却构造不出高亮器"
            );
        }
        for want in [
            "Rust",
            "Markdown",
            "Editpad Log",
            "Editpad TOML",
            "Editpad Dockerfile",
            "Editpad PowerShell",
        ] {
            assert!(names.iter().any(|n| n == want), "表里该有 {want}");
        }
    }

    #[test]
    fn p450_alias_table_covers_the_borrowable_families() {
        for (ext, name) in [
            ("ts", "JavaScript"),
            ("mts", "JavaScript"),
            ("cjs", "JavaScript"),
            ("mjs", "JavaScript"),
            ("scss", "CSS"),
            ("less", "CSS"),
            ("jsonc", "JSON"),
            ("json5", "JSON"),
        ] {
            assert_eq!(syntax_for_extension(ext).as_deref(), Some(name), "{ext}");
        }
        // 刻意不登记：一个扩展名混着三种家族（lock），或内置包没有对应语法（csv、
        // kt、swift），或借道会把**下一行**染错（tsx/jsx，见上面那格实测）。
        for ext in ["lock", "csv", "kt", "swift"] {
            assert_eq!(syntax_for_extension(ext), None, "{ext} 必须仍走嗅探/纯文本");
        }
    }

    #[test]
    fn p450_convention_names_reach_the_dotfiles() {
        use std::path::Path;
        // 为什么要点文件名表：Rust 的 extension() 对「以 . 开头且只有一个点」返回
        // None ⇒ syntect 内置表里 bash 声明的 .bashrc/.profile 那些扩展名永远查不到。
        assert_eq!(Path::new(".env").extension(), None, "前置：Rust 的语义");
        for (name, expected) in [
            (".env", "Editpad TOML"),
            (".gitconfig", "Editpad TOML"),
            (".bashrc", "Bourne Again Shell (bash)"),
            (".bash_profile", "Bourne Again Shell (bash)"),
            ("Dockerfile", "Editpad Dockerfile"),
            ("makefile", "Makefile"),
        ] {
            assert_eq!(
                resolve_language(Some(Path::new(name)), "").as_deref(),
                Some(expected),
                "{name}"
            );
        }
    }

    #[test]
    fn p450_first_line_match_adds_php_html_yaml_but_skips_textile() {
        // 内置包 19 条 first_line_match，此前一条没用
        for (line, expected) in [
            ("<?php ini_set('x', 1);", "PHP"),
            ("<!DOCTYPE html>", "HTML"),
            ("%YAML 1.2", "YAML"),
            ("-*- Mode: C -*-", "C"),
            ("This is pdfTeX, Version 3.14", "LaTeX Log"),
            ("#!/usr/bin/env osascript", "AppleScript"),
        ] {
            assert_eq!(
                first_line_language(line).as_deref(),
                Some(expected),
                "{line}"
            );
        }
        // 唯一的误伤格（实测出来的）：Textile 的判据是一个不锚定的裸词 "textile"
        assert_eq!(
            first_line_language("Just some prose about textile history"),
            None,
            "散文首行提到 textile 不得被判成 Textile"
        );
        // 接线：无扩展名 + 手写嗅探未命中 ⇒ 首行判据接管
        use std::path::Path;
        assert_eq!(
            resolve_language(Some(Path::new("index-no-ext")), "<?php echo 1;").as_deref(),
            Some("PHP")
        );
        // 扩展名永远压过内容（.txt 里写 php 也还是 Plain Text）
        assert_eq!(
            resolve_language(Some(Path::new("note.txt")), "<?php echo 1;").as_deref(),
            Some("Plain Text")
        );
    }

    /// 嗅探用的「首行」必须与编辑器的那一行同域。`str::lines()` 只认 LF 与 CRLF，
    /// 而编辑器的行界是七个字符的全集（定案 R-11／R-22）⇒ 以 VT／FF／NEL／LS／PS
    /// 收尾的第一行会把后面的内容一起喂进 `first_line_match`，而内置判据里的 `.`/`.+`
    /// **跨得到**那些字符（正则默认只有 `\n` 是"点不匹配"的）⇒ 第二行的单词能替第一行
    /// 认领语法。判据＝同一份文档形状换个分隔符必须同结论（八种写法一张表）。
    #[test]
    fn p481_first_line_sniff_stops_at_the_editors_first_line() {
        // 八种行界写法：首行"Top of file"什么都判不出，第二行才是 LaTeX Log 的判据词
        for sep in [
            "\n", "\r", "\r\n", "\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}",
        ] {
            let sample = format!("Top of file{sep}This is pdfTeX, Version 3.14");
            assert_eq!(
                first_line_language(&sample).as_deref(),
                None,
                "分隔符 {sep:?}：首行之外的内容不得替首行认领语法，实得 {:?}",
                first_line_language(&sample)
            );
        }
        // 正对照：首行自己就是 bash 的 shebang ⇒ 无论哪种行界都还是 bash，
        // 既不许被第二行抢走，也不许因为"只截到首行"而丢掉命中
        for sep in [
            "\n", "\r", "\r\n", "\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}",
        ] {
            let sample = format!("#!/bin/sh{sep}This is pdfTeX, Version 3.14");
            assert_eq!(
                first_line_language(&sample).as_deref(),
                Some("Bourne Again Shell (bash)"),
                "分隔符 {sep:?}：首行命中必须照旧成立，实得 {:?}",
                first_line_language(&sample)
            );
        }
        // 首行确实写着 osascript：照旧命中（挡住"干脆不看内容"这种修法）
        assert_eq!(
            first_line_language("#!/usr/bin/env osascript").as_deref(),
            Some("AppleScript"),
            "首行确实写着 osascript：判据该命中"
        );
        assert_eq!(first_line_language(""), None, "空样本仍判不出来");
    }

    #[test]
    fn p450_line_comment_prefix_uses_real_syntax_names() {
        // 旧表挂的是小写 VS Code 名（shellscript/bash/toml/ini/properties），
        // 内置包实名一个都对不上 ⇒ 下面这些全落进 `//`。
        for (name, expected) in [
            ("Bourne Again Shell (bash)", Some("#")),
            ("Shell-Unix-Generic", Some("#")),
            ("Makefile", Some("#")),
            ("Editpad TOML", Some("#")),
            ("Editpad Dockerfile", Some("#")),
            ("Java Properties", Some("#")),
            ("Haskell", Some("--")),
            ("Lisp", Some(";")),
            ("Clojure", Some(";")),
            ("MATLAB", Some("%")),
            ("LaTeX", Some("%")),
            ("Erlang", Some("%")),
            ("ASP", Some("'")),
            ("AppleScript", Some("--")),
            ("Batch File", Some("::")),
            ("Tcl", Some("#")),
            // 本来就对的两支，留着当控制组
            ("Python", Some("#")),
            ("Rust", Some("//")),
            ("SQL", Some("--")),
            // 只有块注释／不是代码的：一个字都不能写
            ("Markdown", None),
            ("JSON", None),
            ("CSS", None),
            ("HTML", None),
            ("XML", None),
            ("Editpad Log", None),
        ] {
            assert_eq!(line_comment_prefix(Some(name)), expected, "{name}");
        }
        // 未设语言＝纯文本路径，沿用既有默认
        assert_eq!(line_comment_prefix(None), Some("//"));
    }

    #[test]
    fn p450_comment_tables_only_name_existing_syntaxes() {
        // 这条才是真正的病根守卫：表里写一个不存在的语法名，编译器一声不响，
        // 症状只是"这门语言的 Ctrl+Q 不对"。逐格对着语法集查一遍。
        for (name, prefix) in COMMENT_PREFIX_TABLE {
            assert!(
                syntax_set().find_syntax_by_name(name).is_some(),
                "COMMENT_PREFIX_TABLE 里的 {name} 不是真实语法名（前缀 {prefix} 永远不会生效）"
            );
        }
        for name in NO_LINE_COMMENT {
            assert!(
                syntax_set().find_syntax_by_name(name).is_some(),
                "NO_LINE_COMMENT 里的 {name} 不是真实语法名"
            );
        }
        // 别名表的目标名同样得存在（Dockerfile 那一格就是这么死的）
        for (_, name) in ALIAS_TABLE {
            assert!(
                syntax_set().find_syntax_by_name(name).is_some(),
                "ALIAS_TABLE 指向了不存在的语法名 {name}"
            );
        }
        // 归属覆盖表亦然
        for (_, name) in EXT_OVERRIDE {
            assert!(
                syntax_set().find_syntax_by_name(name).is_some(),
                "EXT_OVERRIDE 指向了不存在的语法名 {name}"
            );
        }
        for (_, name) in FENCE_ALIAS {
            assert!(
                syntax_set().find_syntax_by_name(name).is_some(),
                "FENCE_ALIAS 指向了不存在的语法名 {name}"
            );
        }
        // 死名本体的墓碑断言：旧代码两处指着它，而当时的用例只比字符串相等，
        // 于是「登记了但一直是纯文本」这件事绿了两年。
        assert!(
            LazyHighlighter::new_by_name("Dockerfile").is_none(),
            "内置包里没有 Dockerfile 这门语法——任何新增别名都必须先过上面那几关"
        );
    }

    #[test]
    fn p450_fence_language_walks_the_same_alias_table() {
        // 改前这里自写「扩展名 + 首字母大写的名」，两套 ⇒ 别名表那批在围栏里走不到
        for (token, expected) in [
            ("toml", "Editpad TOML"),
            ("ini", "Editpad TOML"),
            ("log", "Editpad Log"),
            ("dockerfile", "Editpad Dockerfile"),
            ("ts", "JavaScript"),
            ("rust", "Rust"),
            ("Python", "Python"),
            ("shell", "Bourne Again Shell (bash)"),
            ("docker", "Editpad Dockerfile"),
        ] {
            assert_eq!(
                resolve_fence_language(token).as_deref(),
                Some(expected),
                "{token}"
            );
        }
        // 空串与不认识的串 ⇒ None（整块素色，不嗅探）；console/text 是刻意不登记的
        assert_eq!(resolve_fence_language("  "), None);
        assert_eq!(resolve_fence_language("not-a-language"), None);
        assert_eq!(resolve_fence_language("console"), None);
        assert_eq!(resolve_fence_language("text"), None);
    }

    // ---------- P61 渐进上色（可视区近似上色） ----------

    #[test]
    fn styled_line_approx_colors_without_touching_checkpoints() {
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let total = 2000usize; // 远超内联预算（跳到文中未铺建区的等价物）
        let text_of = &mut |i: usize| format!("let v{i} = {i};");
        assert!(
            hl.strides_missing(1500) > LazyHighlighter::MAX_INLINE_STRIDES,
            "前置：目标行必须超出内联预算"
        );
        let before = hl.checkpoints_len();

        // 近似上色：可视区（anchor = 首个可见行）内的行
        let runs = hl.styled_line_approx(1500, 1490, "let v1500 = 1500;", total, text_of);
        assert!(!runs.is_empty(), "近似上色必须产出着色片段");
        assert_eq!(
            hl.checkpoints_len(),
            before,
            "近似路径不得创建检查点（与精确铺建严格隔离）"
        );

        // 连续下一行：经近似缓存逐行延续，仍产出片段
        let runs2 = hl.styled_line_approx(1501, 1490, "let v1501 = 1501;", total, text_of);
        assert!(!runs2.is_empty());
    }

    #[test]
    fn approx_does_not_poison_exact_path() {
        // 关键契约：近似状态存独立缓存，绝不污染精确路径——
        // 先近似、后精确的结果必须与「从未近似」的对照高亮器完全一致
        let doc: Vec<String> = (0..600)
            .map(|i| format!("let v{i} = {i}; // 注释 {i}"))
            .collect();
        let total = doc.len();
        let text_of = &mut |i: usize| doc[i].clone();

        let mut approxed = LazyHighlighter::new("rs").expect("rust 语法存在");
        for line in [300usize, 301, 302] {
            approxed.styled_line_approx(line, 300, &doc[line], total, text_of);
        }

        // 精确路径：预算内的行（100）+ 跨近似区的行（310，精确补建会
        // 途经近似过的 300..=302——必须走检查点状态而非近似缓存）
        let runs_100 = approxed.styled_line(100, &doc[100], total, text_of);
        let runs_310 = approxed.styled_line(310, &doc[310], total, text_of);

        let mut control = LazyHighlighter::new("rs").expect("rust 语法存在");
        let ctrl_100 = control.styled_line(100, &doc[100], total, text_of);
        let ctrl_310 = control.styled_line(310, &doc[310], total, text_of);

        assert_eq!(runs_100, ctrl_100, "预算内精确结果不受近似影响");
        assert_eq!(runs_310, ctrl_310, "跨近似区的精确结果不得被污染");
    }

    #[test]
    fn approx_state_continues_across_rows() {
        // 跨行块注释：第二行的近似上色应延续第一行的注释态
        // （若无状态延续，第二行按全新状态解析会得到普通代码色）
        let doc_lines = [
            "let a = 1;".to_owned(),
            "/* 跨行注释开始".to_owned(),
            "仍然是注释".to_owned(),
            "let b = 2;".to_owned(),
        ];
        let total = doc_lines.len();
        let text_of = &mut |i: usize| doc_lines[i].clone();
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        let r1 = hl.styled_line_approx(1, 1, &doc_lines[1], total, text_of);
        let r2 = hl.styled_line_approx(2, 1, &doc_lines[2], total, text_of);
        assert!(!r1.is_empty() && !r2.is_empty());
        assert_eq!(
            r1.first().unwrap().color,
            r2.first().unwrap().color,
            "跨行注释态必须经近似缓存延续"
        );
    }

    #[test]
    fn invalidate_clears_approx_and_exact_still_correct() {
        let doc: Vec<String> = (0..300)
            .map(|i| format!("// c{i}\n"))
            .chain(std::iter::once("let tail = 0;".to_owned()))
            .collect();
        let total = doc.len();
        let mut hl = LazyHighlighter::new("rs").expect("rust 语法存在");
        hl.styled_line_approx(250, 250, &doc[250], total, &mut |i| doc[i].clone());

        // 编辑：第 10 行起失效 → 近似缓存整体清空
        hl.invalidate_from(10);

        // 失效后近似重新可用，且精确路径与「从未近似」的对照完全一致
        let mut edited = |i: usize| {
            if i == 300 {
                "let tail = 1;".to_owned()
            } else {
                doc[i].clone()
            }
        };
        let runs = hl.styled_line_approx(250, 250, &edited(250), total, &mut edited);
        assert!(!runs.is_empty());

        let mut control = LazyHighlighter::new("rs").expect("rust 语法存在");
        let expected = control.styled_line(250, &edited(250), total, &mut edited);
        let actual = hl.styled_line(250, &edited(250), total, &mut edited);
        assert_eq!(actual, expected, "失效后精确路径不受近似影响");
    }

    #[test]
    fn p454_no_alias_is_shadowed_with_a_conflicting_target() {
        // 这一格盯的不是「今天对不对」，是「将来改别名会不会静默不生效」：
        // syntax_for_extension 第二层（内置扩展索引）命中就 return，别名永远走不到。
        // 实测内置包与别名表重名的有 5 条，全部**同值**，所以今天无害；但把某条的
        // 目标改成别的名字，光看代码会以为改了、行为一点没动。
        let mut shadowed: Vec<&str> = Vec::new();
        for (ext, target) in ALIAS_TABLE {
            if let Some(builtin) = syntax_set().find_syntax_by_extension(ext) {
                assert_eq!(
                    builtin.name.as_str(),
                    *target,
                    "别名 {ext} 被内置索引遮蔽且目标不一致＝这条改动静默失效（要么改内置那一头，\
                     要么把这条从别名表里摘掉并说明谁接住）"
                );
                shadowed.push(ext);
            }
        }
        // 现量的遮蔽名单（2026-10-17 跑出来的 5 条）。哪天内置包不声明它了，这条会红，
        // 那正是「重新量一遍哪一层在干活」的信号。
        for ext in ["markdown", "md", "mk", "yml", "txt"] {
            assert!(shadowed.contains(&ext), "{ext} 应当仍被内置索引命中");
        }
        // 反面对照：这几条内置索引查不到 ⇒ 别名是真在干活的（含本轮新加的 luau）
        for ext in ["luau", "ts", "jsonc", "ps1", "toml", "dockerfile"] {
            assert!(
                syntax_set().find_syntax_by_extension(ext).is_none(),
                "{ext} 不该被内置索引命中，否则别名那一层是摆设"
            );
        }
    }

    #[test]
    fn p454_luau_borrows_lua_without_adding_a_new_leak() {
        // 借道能不能留，判据是「借道**新增**了什么」，不是「这门语法干不干净」。
        // ⚠️ 夹具口径：借道一律走生产那两条——先 `syntax_for_extension` 判名，再
        // `new_by_name` 构造。`LazyHighlighter::new(ext)` 只问内置扩展索引（:205），
        // 别名层在它之后，拿它测借道会得出「借了也不生效」的假结论。
        let name = syntax_for_extension("luau").expect("luau 经别名表可达 Lua");
        assert_eq!(name, "Lua");
        let mut lua = LazyHighlighter::new_by_name(&name).expect("Lua 语法存在");
        // ① 正确的 Luau 写法（单引号串、类型标注、`--` 注释）不跨行漏状态：
        //    行首有分色、下一行也照常分色。
        let typed = lua.styled_line(
            0,
            "local name: string = 'roblox' -- note",
            usize::MAX,
            &mut |_| String::new(),
        );
        assert!(typed.len() >= 2, "类型行应该分色：{typed:?}");
        let after_typed = lua.styled_line(1, "local n = 42", usize::MAX, &mut |_| String::new());
        assert!(
            after_typed.len() >= 2,
            "正确行之后应该照常分色：{after_typed:?}"
        );
        // ② 现量到的一条**真病**（本轮量出来的，写下来免得下轮再猜）：`"` 不闭合时
        //    Lua 的串上下文跨行存活，下一行整行串色（实测＝18 列一整段）。
        //    这不否决借道，两个理由：触发物本身是语法错误的代码；且同一门语法作用于
        //    `.lua` 本尊就是这个结果＝借道没有新增任何东西。对照 tsx/jsx 那一格——
        //    那里的触发物是**每天在写的正确代码**，所以退回纯文本。
        //    这条断言是墓碑：哪天内置 Lua 语法修了它，这里会红，届时回来重判 ①。
        let mut leak = LazyHighlighter::new_by_name("Lua").unwrap();
        leak.styled_line(0, "local s = \"unbalanced", usize::MAX, &mut |_| {
            String::new()
        });
        let leaked = leak.styled_line(1, "local n = 42", usize::MAX, &mut |_| String::new());
        assert_eq!(
            leaked.len(),
            1,
            "未闭合引号不再跨行＝②那段账要重记：{leaked:?}"
        );
    }

    #[test]
    fn p454_fence_tokens_cover_the_python_version_forms() {
        // 现量：改前 `python3`/`python2` 两格都是 None（整块素色）。`py`/`py3` 本来就通，
        // 走的是扩展名那一层，不是别名——所以补的只有版本号全称这两形。
        for (token, expected) in [
            ("python3", "Python"),
            ("python2", "Python"),
            ("py", "Python"),
            ("py3", "Python"),
            ("python", "Python"),
        ] {
            assert_eq!(
                resolve_fence_language(token).as_deref(),
                Some(expected),
                "{token}"
            );
        }
        // 刻意划到的 scope 线：`py2` 这种简写不在 GFM 习惯写法里，没给它领额度。
        // 哪天要补，这条会红——那时顺便把上面那条注释一起改了。
        assert_eq!(resolve_fence_language("py2"), None);
    }

    #[test]
    fn p454_java_names_its_line_comment_prefix_explicitly() {
        // **结构断言**，不是行为断言：只比 `line_comment_prefix(Some("Java"))` 摘掉表项
        // 照样绿（兜底分支给同一个值），那条红就照不出「对得很巧合」这一格。
        assert!(
            COMMENT_PREFIX_TABLE
                .iter()
                .any(|(n, p)| *n == "Java" && *p == "//"),
            "Java 必须显式登记在 COMMENT_PREFIX_TABLE，不许靠 _ => \"//\" 蒙对"
        );
        assert_eq!(line_comment_prefix(Some("Java")), Some("//"));
    }

    // ---------- 档5：syntect metadata（本轮先只进测试，产品判据下一笔再接） ----------

    #[test]
    fn p455_default_metadata_is_loaded_and_its_patterns_survive_fancy_regex() {
        // 为什么这一格必须排在任何"用 metadata 做判据"的代码之前：syntect 的 `Regex`
        // 存的是**字符串**，首次使用才编译（regex.rs 的 `OnceCell`），而编译失败走
        // `.expect("regex string should be pre-tested")`＝panic。本仓是 fancy-regex 分支，
        // 默认 metadata 里混着 Oniguruma 专有形状。⇒「谁调用 metadata 的正则」＝
        // 「谁负责它 panic 不 panic」。这一笔不调用，只把名单量出来钉住。
        let md = syntax_set().metadata();
        let mut checked = 0usize;
        // 用元组收，别拿 `format!` 拼成串再拆回去：错误信息里也有冒号，拆一次错一次。
        let mut uncompilable: Vec<(String, String, String)> = Vec::new();
        let mut empty_patterns: Vec<(String, String)> = Vec::new();
        for set in &md.scoped_metadata {
            let items = &set.items;
            let fields: [(&str, Option<&syntect::parsing::Regex>); 5] = [
                ("increase", items.increase_indent_pattern.as_ref()),
                ("decrease", items.decrease_indent_pattern.as_ref()),
                ("bracket", items.bracket_indent_next_line_pattern.as_ref()),
                ("disable", items.disable_indent_next_line_pattern.as_ref()),
                ("unindented", items.unindented_line_pattern.as_ref()),
            ];
            for (field, re) in fields {
                let Some(re) = re else { continue };
                checked += 1;
                let pat = re.regex_str();
                if pat.is_empty() {
                    // 空正则＝匹配一切：任何「非空即生效」的判据被它一句话废掉
                    empty_patterns.push((set.selector_string.clone(), field.to_owned()));
                    continue;
                }
                if let Some(err) = syntect::parsing::Regex::try_compile(pat) {
                    uncompilable.push((
                        set.selector_string.clone(),
                        field.to_owned(),
                        err.to_string().replace('\n', " "),
                    ));
                }
            }
        }
        assert!(
            checked > 0,
            "一条正则都没扫到＝metadata 根本没加载（特性没生效）"
        );
        // 现量（2026-10-17，69 条正则全扫）：默认 metadata 里有 **2 条在 fancy-regex 下
        // 编不过**（一条 Oniguruma 反向引用、一条括号形状解析不动），以及 **1 条空串**
        // （空正则＝匹配一切，任何「非空即生效」的判据被它一句话废掉）。
        // 这两份名单就是「谁能被调用、谁绝对不能」的账——调用其中任何一条＝进程 panic
        // （syntect 那边是 `.expect`，不是 Err）。
        const UNCOMPILABLE: &[(&str, &str)] = &[
            (
                "source.php - comment - meta.embedded.html - string - meta.heredoc-end, \
                 meta.html-newline-after-php",
                "increase",
            ),
            ("text.html", "bracket"),
        ];
        const EMPTY: &[(&str, &str)] = &[("source.python", "disable")];
        for (sel, field, err) in &uncompilable {
            assert!(
                UNCOMPILABLE.iter().any(|(s, f)| s == sel && f == field),
                "新出现一条 fancy-regex 编不过的判据：{sel} @ {field}＝内置包换过，调用面要重判\
                 （这一条一旦被调用就是 panic，不是少个颜色）。错误＝{err}"
            );
        }
        for (sel, field) in &empty_patterns {
            assert!(
                EMPTY.iter().any(|(s, f)| s == sel && f == field),
                "新出现一条空串判据：{sel} @ {field}＝空正则匹配一切，会废掉整条判据"
            );
        }
        // 口径讲清楚：这条用例守的是「不会有**新的**雷被调用」，不守「雷还在」。
        // 上面那两条哪天被上游修好，它不会红；总数这一格才是漂移探测器。
        assert_eq!(
            checked, 69,
            "默认 metadata 的正则总数变了＝内置包换过，两份雷区名单要重量"
        );
        // 头名裁决：本轮要用的那四门，一条都不许落在雷区里。
        for (sel, field, _) in &uncompilable {
            for target in ["source.java", "source.lua", "source.python", "source.yaml"] {
                assert!(
                    !sel.contains(target),
                    "{target} 的 {field} 判据编不过＝缩进那一档对它只能用手写表"
                );
            }
        }
    }

    #[test]
    fn p455_metadata_answers_for_the_four_languages_but_is_not_the_authority() {
        let ss = syntax_set();
        for (name, line, block) in [
            ("Java", Some("// "), Some(("/*", "*/"))),
            ("Lua", Some("-- "), Some(("--[[", "--]]"))),
            ("Python", Some("# "), None),
            ("YAML", Some("# "), None),
        ] {
            let syntax = ss.find_syntax_by_name(name).expect(name);
            let md = ss
                .metadata()
                .metadata_for_scope(std::slice::from_ref(&syntax.scope));
            assert_eq!(md.line_comment(), line, "{name} 行注释");
            assert_eq!(md.block_comment(), block, "{name} 块注释");
        }
        // ⚠️ 尾随空格是**契约**不是笔误：metadata 给 `"// "`，而编辑器那一侧
        // （`toggle_line_comment`）自己在前缀后再补一个空格。B3 接进来时必须 trim_end，
        // 否则 Java 页 Ctrl+Q 写出 `//  `（两个空格），且解包那半按长度剥会剥错位。
        assert_eq!(
            line_comment_prefix(Some("Java")),
            Some("//"),
            "对照：本仓现在的写法不带尾随空格"
        );
        // metadata **不能当唯一权威**的那一格：内置判据给 JSON 一个 `"// "`，
        // 而严格 JSON 根本没有注释——本仓刻意判它「一个字都不写」。
        // 下一笔的优先级必须是：否决表 → metadata → 手写表 → 兜底。
        let json = ss.find_syntax_by_name("JSON").expect("JSON");
        let json_md = ss
            .metadata()
            .metadata_for_scope(std::slice::from_ref(&json.scope));
        assert_eq!(
            json_md.line_comment(),
            Some("// "),
            "前置：metadata 确实给 JSON 编了一个前缀"
        );
        assert_eq!(line_comment_prefix(Some("JSON")), None, "本仓的否决不能丢");
        // 我们自嵌的四份语法走 `.sublime-syntax` 的 YAML 加载器，而它**不读** metadata
        // （注释/缩进数据住在独立的 `.tmPreferences` 里，且 `LoadMetadata` 是 pub(crate)）
        // ⇒ 这四门永远只能靠手写表。这一格是「表为什么还得留着」的证据。
        for name in [
            "Editpad Log",
            "Editpad TOML",
            "Editpad Dockerfile",
            "Editpad PowerShell",
        ] {
            let syntax = ss.find_syntax_by_name(name).expect(name);
            let md = ss
                .metadata()
                .metadata_for_scope(std::slice::from_ref(&syntax.scope));
            assert!(
                md.line_comment().is_none(),
                "{name} 本该拿不到 metadata（拿到了说明内置包或加载器变了）"
            );
        }
    }

    // ---------- 档5 第二笔：手写表与 metadata 的分歧，先量成名单再动判据 ----------

    #[test]
    fn p456_handwritten_comment_table_diverges_from_metadata_only_where_named() {
        // 这一格**不动产品行为**。它量的是：下一笔把判据换成 metadata 之后，
        // 谁给 Ctrl+Q 的答案会变。变的那些必须逐一点名，不许靠「反正都更准」带过。
        // 只比 metadata **有答案**的格——没带 `.tmPreferences` 的那些（含我们自嵌的四份）
        // 本来就归手写表管，不构成"分歧"。
        let ss = syntax_set();
        let mut diverging: Vec<(String, Option<&'static str>, String)> = Vec::new();
        let mut agreed = 0usize;
        for syntax in ss.syntaxes() {
            let md_set = ss
                .metadata()
                .metadata_for_scope(std::slice::from_ref(&syntax.scope));
            let Some(md_line) = md_set.line_comment() else {
                continue;
            };
            let ours = line_comment_prefix(Some(syntax.name.as_str()));
            if Some(md_line.trim_end()) == ours {
                agreed += 1;
            } else {
                diverging.push((syntax.name.clone(), ours, md_line.to_owned()));
            }
        }
        assert!(agreed > 0, "一格都没对上＝判据接错了门");
        // 现量（2026-10-17）：内置 metadata 对行注释**有答案**的一共 45 门，其中 41 门
        // 与本仓一致；分歧只剩下面这 4 格。每一格都是**做过的决定**，不是漏登记——
        // 所以这一笔不跟它们改。
        const NAMED_VETOES: &[(&str, &str)] = &[
            // 表里明知内置给 `rem ` 仍选 `::`（那是上一轮写在注释里的取舍，不是笔误）。
            ("Batch File", "内置给 rem，本仓刻意用 ::"),
            // 两种 literate 方言各对一半：Bird 风格代码行里 `--` 才是注释，LaTeX 风格是 `%`。
            // 本仓按 Haskell 家族统一 `--`，不为方言再拆一层。
            ("Literate Haskell", "内置给 %，本仓随 Haskell 家族取 --"),
            // 严格 JSON 根本没有注释：内置那个 `// ` 是"能骗过编辑器、骗不过解析器"的前缀。
            ("JSON", "否决表压过内置"),
            // reStructuredText 不是代码：行首插 `..` 是把正文改成指令/注释块，与 Markdown 同理。
            ("reStructuredText", "否决表压过内置"),
        ];
        let got: Vec<&str> = diverging.iter().map(|(n, _, _)| n.as_str()).collect();
        for (name, why) in NAMED_VETOES {
            assert!(
                got.contains(name),
                "名单里的 {name} 不见了＝判据变了，{why}"
            );
        }
        for (name, ours, md) in &diverging {
            assert!(
                NAMED_VETOES.iter().any(|(n, _)| n == name),
                "新出现一格分歧：{name} 本仓 {ours:?} / 内置 {md:?}＝内置包换过或判据被动过，\
                 这一格要先定性（谁的对）再决定改谁"
            );
        }
        assert_eq!(
            diverging.len(),
            NAMED_VETOES.len(),
            "分歧格数与名单不符（多出来的会由上一条抓住，这条兜反向）"
        );
    }

    #[test]
    fn p456_metadata_fills_the_gap_the_tables_never_named() {
        // 这一档真正的收益不在那 4 格分歧，在**表外的那些门不再靠猜**：
        // Ruby Haml 两张表都没登记，此前一路落到 `Some("//")` 那个兜底——
        // 而它的前缀是 `/`（内置 metadata 早就带着，只是没人读）。
        assert_eq!(line_comment_prefix(Some("Ruby Haml")), Some("/"));
        // 表外、且内置也没给答案的，仍然走兜底（这一格证明兜底没被摘掉）
        assert_eq!(line_comment_prefix(Some("Not A Real Syntax")), Some("//"));
        assert_eq!(
            line_comment_prefix(None),
            Some("//"),
            "未设语言＝纯文本路径"
        );
    }

    #[test]
    fn p456_no_prefix_ever_carries_a_trailing_space() {
        // 全局不变量：79 门里任何一门拿到的前缀都**不许带空白、也不许是空串**。
        // 病根：内置 metadata 存的 `"// "`／`"# "` 自带一个空格，而
        // `toggle_line_comment` 自己在前缀后再补一个 ⇒ 不 trim 就写两个空格，
        // 且解包那半按 `prefix.len()` 剥会剥错位。这一条比逐门断言便宜，且覆盖
        // 内置包哪天新增的语法。
        for syntax in syntax_set().syntaxes() {
            if let Some(prefix) = line_comment_prefix(Some(syntax.name.as_str())) {
                assert!(
                    !prefix.is_empty() && !prefix.ends_with(' ') && !prefix.ends_with('\t'),
                    "{} 的前缀 {prefix:?} 带空白＝Ctrl+Q 会写两个空格，解包也会错位",
                    syntax.name
                );
            }
        }
    }

    #[test]
    fn p457_shipped_metadata_answers_block_comments_for_39_languages() {
        // 现量哨兵转正：内置包里正好 39 门带 `block_comment`（本轮探针跑出来的名单
        // 已收进下面的 `p457_block_*` 三条）。这条不是覆盖率装饰，是**数据源漂移探测器**：
        // 哪天 syntect 换包，下面那三条形如"谁被否决"的账就全要重核。
        let ss = syntax_set();
        let mut found = 0usize;
        for s in ss.syntaxes() {
            let md = ss
                .metadata()
                .metadata_for_scope(std::slice::from_ref(&s.scope));
            if md
                .items
                .iter()
                .any(|(_, set)| set.items.block_comment.is_some())
            {
                found += 1;
            }
        }
        assert_eq!(
            found, 39,
            "内置包带 block_comment 的语法数变了＝数据源换过，否决表与用例要重量"
        );
    }

    /// 现量名单的取样核对：本仓的动作层要用的是**能不能插**，不是"有没有数据"。
    ///
    /// ⚠️ 本轮量到的一条形状差：**成对标记自带空格的有无**——HTML/XML 给的是
    /// `("<!-- ", " -->")`（带空格），C 家族给 `("/*", "*/")`（不带）。
    /// ⇒ 动作层必须**原样插**，绝不自己再补空格；解包也按原样剥。
    /// （行注释那边正相反：内置一律带一个尾随空格，本仓刻意 `trim_end` 后自己补——
    /// 两张表的口径不同，各自有用例钉住，别照着抄。）
    #[test]
    fn p457_block_delims_read_the_shipped_values() {
        // 下面这批值是本轮**现量**的（先跑收集器一次性打出来，再逐格钉住）
        for (name, expect) in [
            ("Java", Some(("/*", "*/"))),
            ("C++", Some(("/*", "*/"))),
            ("CSS", Some(("/*", "*/"))),
            ("Rust", Some(("/*", "*/"))),
            ("SQL", Some(("/*", "*/"))),
            ("Lua", Some(("--[[", "--]]"))),
            ("Haskell", Some(("{-", "-}"))),
            // 这三对**自带空格**（第一版我把它们抄成了不带空格的形状，测试立刻打回）
            ("OCaml", Some(("(* ", " *)"))),
            ("Lisp", Some(("#| ", " |#"))),
            ("Pascal", Some(("{ ", " }"))),
            // ⚠️ 这一对**自带空格**：内置给的就是 `"<!-- "` 与 `" -->"`。
            ("HTML", Some(("<!-- ", " -->"))),
            ("XML", Some(("<!-- ", " -->"))),
            // 我们自嵌的那份：metadata 给不出，靠手写表接住
            ("Editpad PowerShell", Some(("<#", "#>"))),
            // 内置没给成对标记的 ⇒ None，动作层于是拒绝（一个字符都不写）
            ("Python", None),
            ("YAML", None),
            ("Bourne Again Shell (bash)", None),
            ("Makefile", None),
            ("Plain Text", None),
            ("Editpad Log", None),
            ("Editpad TOML", None),
            ("Editpad Dockerfile", None),
        ] {
            assert_eq!(block_comment_delims(Some(name)), expect, "{name}");
        }
        // 没判出语言的页（纯文本路径）：一个成对标记都不插
        assert_eq!(block_comment_delims(None), None);
    }

    /// 三格否决各自都要**先证明数据源确实给了**，否则"拒绝"可能是拒了一个不存在的输入
    /// （那种红永远照不出来——本档第 331 轮 Dockerfile 死名的同族病）。
    #[test]
    fn p457_block_vetoes_are_named_and_proven() {
        let raw = |name: &str| {
            let ss = syntax_set();
            let s = ss.find_syntax_by_name(name)?;
            let md = ss
                .metadata()
                .metadata_for_scope(std::slice::from_ref(&s.scope));
            md.items.iter().find_map(|(_, set)| {
                set.items
                    .block_comment
                    .as_ref()
                    .map(|(o, c)| (o.as_str(), c.as_str()))
            })
        };
        // ① JSON：内置给了 `/* */`，本仓刻意不要（严格 JSON 没有注释）
        assert_eq!(
            raw("JSON"),
            Some(("/*", "*/")),
            "前置：内置确实给了 JSON 一对"
        );
        assert_eq!(block_comment_delims(Some("JSON")), None, "否决必须压过内置");
        // ② Ruby：内置给 `=begin/=end`，而那一对必须顶格，本动作插在缩进后＝坏代码
        assert_eq!(
            raw("Ruby"),
            Some(("=begin", "=end")),
            "前置：内置给的是必须顶格的那一对"
        );
        assert_eq!(
            block_comment_delims(Some("Ruby")),
            None,
            "顶格约束不许被绕过"
        );
        // ③ MATLAB：形状否决（标记自带换行）——它**不在**名字表里，是被规则挡住的
        let matlab = raw("MATLAB").expect("前置：MATLAB 有 block_comment");
        assert!(
            matlab.0.contains('\n') || matlab.1.contains('\n'),
            "前置：MATLAB 的标记自带换行，实测 {matlab:?}"
        );
        assert_eq!(
            block_comment_delims(Some("MATLAB")),
            None,
            "含换行的成对标记一律当没有（插在本行前后是坏代码）"
        );
    }

    #[test]
    fn p457_block_tables_only_name_existing_syntaxes() {
        // 与 :2207 那族同一条守卫：表里写一个不存在的语法名，编译器一声不响，
        // 症状只是"那门语言的块注释不对"。
        let names = available_syntax_names();
        for name in NO_BLOCK_COMMENT {
            assert!(
                names.iter().any(|n| n == name),
                "NO_BLOCK_COMMENT 里的 {name} 不是真实语法名"
            );
        }
        for (name, open, close) in BLOCK_COMMENT_TABLE {
            assert!(
                names.iter().any(|n| n == name),
                "BLOCK_COMMENT_TABLE 里的 {name} 不是真实语法名"
            );
            assert!(
                !open.is_empty() && !close.is_empty(),
                "{name} 的成对标记不许是空串"
            );
        }
    }

    #[test]
    fn p457_block_delims_never_hand_back_a_newline_or_empty_pair() {
        // 全局不变量（与 `p456_no_prefix_ever_carries_a_trailing_space` 同形）：
        // 79 门里任何一门拿到的成对标记都必须非空、不含换行。
        // 动作层把开标记插在**行内**，含换行的标记会一行插出一个新行＝坏代码。
        for syntax in syntax_set().syntaxes() {
            if let Some((open, close)) = block_comment_delims(Some(syntax.name.as_str())) {
                for d in [open, close] {
                    assert!(
                        !d.is_empty() && !d.contains('\n') && !d.contains('\r'),
                        "{} 的成对标记 {d:?} 含换行或为空",
                        syntax.name
                    );
                }
            }
        }
    }
}
