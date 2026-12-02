//! 8.4：统一日志分级 / 输出串行化 / 文件轮转。
//!
//! ## 为什么需要它
//! 阶段 7 的 `main.rs` 每轮对每个事件裸 `println!`：固件 BLE 未连时约每 0.83s 自发 PONG，
//! 捕获态 `[MOUSE] RAW` 20ms 节流 ≈50 行/秒，30 分钟曾产生 7837 行，人工几乎无法读；
//! 8.1 真机还观测到 `dx=6Frames(1)` 这类 **stdout/stderr 跨线程行交错**。
//!
//! ## 设计
//! - **两级门控**：`console_level` 来自 `[app] log_level` / `--log-level`（默认 `Info`）；
//!   配置了 `log_file` 时**文件始终记录到 Trace**（排障用全量），控制台只输出 `Info` 及以上。
//! - **串行化**：所有输出在**同一把全局 Mutex** 内以「单次 `write_all` 写整行（含 `\n`）」完成；
//!   钩子线程的诊断输出通过 [`diag_sink`] 注入，也走同一把锁（见 `input-hook::diag_emit`）。
//! - **钩子线程零开销**：高频 TRACE 在 `input-hook` 里先用 `diag_enabled(4)` 原子位早退，
//!   连字符串都不格式化（LL 回调里不取锁、不做 IO，阶段 7 红线）。
//! - **按大小轮转**：单文件上限 [`MAX_FILE_BYTES`]（10 MiB），保留 [`KEEP_FILES`]（3）份，
//!   纯函数 [`should_rotate`] / [`rotated_path`] 可单测。
//! - **不中断启动**：日志文件打不开（目录不存在 / 无权限）只降级为「仅控制台」并返回警告。
//!
//! ⚠️ `[STAT]` 与退出摘要走 [`emit_raw`]：**保持原文格式不变**（8.1 / 8.8 的
//! `grep -E '^\[STAT'` 脚本依赖它），但同样受级别门控与输出锁保护。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// 日志级别；**数值越小越严重**，`should_log` 用 `msg <= cfg` 判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
    Trace = 4,
}

impl Level {
    /// 小写配置值（`config.rs::LOG_LEVELS` 用同一组字符串）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
            Level::Trace => "trace",
        }
    }

    /// 行前缀里的大写标签。
    pub const fn label(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// `input-hook` 注入通道用 u8 传级别（避免反向依赖），非法值回退 `Info`。
    pub const fn from_u8(v: u8) -> Level {
        match v {
            0 => Level::Error,
            1 => Level::Warn,
            2 => Level::Info,
            3 => Level::Debug,
            4 => Level::Trace,
            _ => Level::Info,
        }
    }
}

/// 解析配置/CLI 的级别字符串：忽略大小写与首尾空白，非法值一律回退 `Info`
/// （`config.rs::validate` 也会把非法值钳回 `info`，两处行为一致）。
pub fn parse_level(s: &str) -> Level {
    match s.trim().to_ascii_lowercase().as_str() {
        "error" => Level::Error,
        "warn" => Level::Warn,
        "info" => Level::Info,
        "debug" => Level::Debug,
        "trace" => Level::Trace,
        _ => Level::Info,
    }
}

/// 核心分级判据：`msg` 比 `cfg` 更严重或相等才输出。
///
/// 例如 `cfg=Info` 时 `Error/Warn/Info` 通过，`Debug/Trace` 被丢弃；
/// `cfg=Error` 时**只剩 Error**（WARN/INFO 也不输出，但 ERROR 永不被过滤）。
pub const fn should_log(cfg: Level, msg: Level) -> bool {
    (msg as u8) <= (cfg as u8)
}

/// 单文件上限（10 MiB）。
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// 轮转保留的历史份数（`.1` 最新、`.3` 最老）。
pub const KEEP_FILES: u32 = 3;

/// 纯轮转阈值：写入 `incoming` 字节后是否会超过 `max`。
pub const fn should_rotate(current: u64, incoming: u64, max: u64) -> bool {
    current.saturating_add(incoming) > max
}

/// 第 `idx` 份历史文件名（`base.log` → `base.log.1`）。
pub fn rotated_path(base: &Path, idx: u32) -> PathBuf {
    PathBuf::from(format!("{}.{}", base.to_string_lossy(), idx))
}

/// 毫秒时间戳 → `HH:MM:SS.mmm`（UTC 当天；纯函数，便于单测）。
pub fn format_timestamp(ms_since_epoch: u64) -> String {
    let total_secs = ms_since_epoch / 1000;
    let h = (total_secs / 3600) % 24;
    let m = (total_secs / 60) % 60;
    let s = total_secs % 60;
    let milli = ms_since_epoch % 1000;
    format!("{h:02}:{m:02}:{s:02}.{milli:03}")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 统一的带前缀整行（含末尾 `\n`）：`[HH:MM:SS.mmm][INFO] message\n`。
pub fn format_line(level: Level, ms_since_epoch: u64, msg: &str) -> String {
    format!(
        "[{}][{}] {}\n",
        format_timestamp(ms_since_epoch),
        level.label(),
        msg
    )
}

/// `[STAT]` / 退出摘要专用：保留原文、只补换行。
pub fn format_raw(msg: &str) -> String {
    format!("{msg}\n")
}

/// `[STAT]` 60s 摘要行 —— **格式与阶段 7 完全一致**（8.1 / 8.8 的 grep 脚本依赖），
/// 抽成纯函数以便单测锁死字段。
pub fn format_stat(
    now_ms: u64,
    frames: u64,
    lost: u64,
    dropped: u64,
    dropped_events: u64,
    rss: Option<u64>,
    cpu_pct: f64,
) -> String {
    let rss_s = rss
        .map(|b| format!("{:.1}MB", b as f64 / (1024.0 * 1024.0)))
        .unwrap_or_else(|| "n/a".to_string());
    format!(
        "[STAT t+{:.0}s] frames={frames} lost={lost} dropped={dropped} dropped_events={dropped_events} rss={rss_s} cpu={cpu_pct:.1}%",
        now_ms as f64 / 1000.0
    )
}

// ---------------------------------------------------------------------------
// 文件输出（按大小轮转）
// ---------------------------------------------------------------------------

struct RollingFile {
    base: PathBuf,
    /// `Option` 是为了轮转时能先 drop 句柄：Windows 不允许 rename 一个仍被打开的文件。
    current: Option<File>,
    size: u64,
    max_bytes: u64,
}

impl RollingFile {
    fn open(base: &Path, max_bytes: u64) -> io::Result<Self> {
        if let Some(parent) = base.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let f = OpenOptions::new().create(true).append(true).open(base)?;
        let size = fs::metadata(base).map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            base: base.to_path_buf(),
            current: Some(f),
            size,
            max_bytes,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(f) = self.current.as_mut() {
            let _ = f.flush();
        }
        // 先关句柄，Windows 才能 rename。
        self.current.take();

        let oldest = rotated_path(&self.base, KEEP_FILES);
        if oldest.exists() {
            fs::remove_file(&oldest)?;
        }
        for i in (1..KEEP_FILES).rev() {
            let from = rotated_path(&self.base, i);
            let to = rotated_path(&self.base, i + 1);
            if from.exists() {
                fs::rename(&from, &to)?;
            }
        }
        let first = rotated_path(&self.base, 1);
        if self.base.exists() {
            fs::rename(&self.base, &first)?;
        }
        let f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.base)?;
        self.current = Some(f);
        self.size = 0;
        Ok(())
    }

    fn write_line(&mut self, line: &str) {
        let n = line.len() as u64;
        if should_rotate(self.size, n, self.max_bytes) && self.rotate().is_err() {
            // 轮转失败不中断日志：继续往当前文件追加（可能暂时超限）。
            if self.current.is_none() {
                self.current = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.base)
                    .ok();
            }
        }
        if let Some(f) = self.current.as_mut() {
            if f.write_all(line.as_bytes()).is_ok() {
                self.size = self.size.saturating_add(n);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 全局 logger
// ---------------------------------------------------------------------------

struct Inner {
    console_level: Level,
    /// 配了文件就全量记录到 Trace（排障），与控制台级别解耦。
    file_level: Level,
    file: Option<RollingFile>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            console_level: Level::Info,
            file_level: Level::Info,
            file: None,
        }
    }
}

static LOGGER: OnceLock<Mutex<Inner>> = OnceLock::new();

fn lock_inner() -> std::sync::MutexGuard<'static, Inner> {
    // 未 init 也能安全输出（默认 Info 仅控制台）；poison 时恢复锁而不是 panic。
    LOGGER
        .get_or_init(|| Mutex::new(Inner::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// 初始化日志。重复调用会**更新**现有配置（生产只调一次；测试可重设）。
///
/// `log_file` 为空 = 仅控制台；非空 = 同时写文件（自动建父目录）。
/// 文件打不开只降级为仅控制台，并通过 `Err(String)` 返回一条 WARN 文本，绝不中断启动。
pub fn init(console_level: Level, log_file: &str) -> Result<(), String> {
    let (file, warn) = if log_file.trim().is_empty() {
        (None, None)
    } else {
        match RollingFile::open(Path::new(log_file.trim()), MAX_FILE_BYTES) {
            Ok(f) => (Some(f), None),
            Err(e) => (
                None,
                Some(format!(
                    "日志文件 {log_file:?} 打开失败（{e}）；降级为仅控制台输出"
                )),
            ),
        }
    };
    let file_level = if file.is_some() {
        Level::Trace
    } else {
        console_level
    };
    {
        let mut g = lock_inner();
        g.console_level = console_level;
        g.file_level = file_level;
        g.file = file;
    }
    match warn {
        Some(w) => Err(w),
        None => Ok(()),
    }
}

/// 当前「会产生输出」的最高级别，用于告诉 `input-hook` 哪些诊断值得格式化。
pub fn max_level_u8() -> u8 {
    let g = lock_inner();
    let m = if g.console_level > g.file_level {
        g.console_level
    } else {
        g.file_level
    };
    m.as_u8()
}

/// 供 `input_hook::set_diagnostic_sink` 注入的函数指针（签名 `fn(u8, &str)`）。
/// 钩子线程的诊断因此与主线程共用同一把输出锁，杜绝行交错。
pub fn diag_sink(level: u8, msg: &str) {
    emit(Level::from_u8(level), msg);
}

/// 输出一条带 `[时间戳][级别]` 前缀的日志。
pub fn emit(level: Level, msg: &str) {
    let line = format_line(level, now_ms(), msg);
    write_inner(level, &line);
}

/// 输出一条**不加前缀**的原文行（`[STAT]` / 退出摘要专用），仍受级别门控与输出锁保护。
pub fn emit_raw(level: Level, msg: &str) {
    let line = format_raw(msg);
    write_inner(level, &line);
}

fn write_inner(level: Level, line: &str) {
    let mut g = lock_inner();
    let to_console = should_log(g.console_level, level);
    let to_file = g.file.is_some() && should_log(g.file_level, level);
    if !to_console && !to_file {
        return;
    }
    if to_console {
        // 单次 write_all 整行（含 \n），临界区内完成 → 跨线程不会半行交错。
        let _ = io::stdout().write_all(line.as_bytes());
    }
    if let Some(f) = g.file.as_mut() {
        f.write_line(line);
    }
}

/// 便捷函数（宏内部使用；也可直接调用）。
#[doc(hidden)]
pub fn __emit_args(level: Level, args: std::fmt::Arguments<'_>) {
    emit(level, &args.to_string());
}

#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::logging::__emit_args($crate::logging::Level::Error, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::logging::__emit_args($crate::logging::Level::Warn, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::logging::__emit_args($crate::logging::Level::Info, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => { $crate::logging::__emit_args($crate::logging::Level::Debug, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_trace {
    ($($arg:tt)*) => { $crate::logging::__emit_args($crate::logging::Level::Trace, format_args!($($arg)*)) };
}

// ============================== 单元测试 ==============================

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn level_order_and_should_log_full_matrix() {
        let all = [
            Level::Error,
            Level::Warn,
            Level::Info,
            Level::Debug,
            Level::Trace,
        ];
        // 期望矩阵：cfg 行 × msg 列，msg <= cfg 才为 true。
        for (i, &cfg) in all.iter().enumerate() {
            for (j, &msg) in all.iter().enumerate() {
                assert_eq!(
                    should_log(cfg, msg),
                    j <= i,
                    "cfg={cfg:?} msg={msg:?} 应为 {}",
                    j <= i
                );
            }
        }
        // 关键红线：任何级别下 ERROR 都不能被过滤。
        for &cfg in &all {
            assert!(should_log(cfg, Level::Error), "ERROR 在 {cfg:?} 下丢失");
        }
        // 默认 Info：WARN/ERROR/INFO 保留，DEBUG/TRACE 关。
        assert!(should_log(Level::Info, Level::Warn));
        assert!(should_log(Level::Info, Level::Info));
        assert!(!should_log(Level::Info, Level::Debug));
        assert!(!should_log(Level::Info, Level::Trace));
    }

    #[test]
    fn parse_level_case_insensitive_and_illegal_falls_back_to_info() {
        for (s, want) in [
            ("error", Level::Error),
            ("WARN", Level::Warn),
            (" Info ", Level::Info),
            ("DEBUG", Level::Debug),
            ("TrAcE", Level::Trace),
            ("verbose", Level::Info),
            ("", Level::Info),
            ("warning", Level::Info),
        ] {
            assert_eq!(parse_level(s), want, "parse {s:?}");
        }
        for l in [
            Level::Error,
            Level::Warn,
            Level::Info,
            Level::Debug,
            Level::Trace,
        ] {
            assert_eq!(parse_level(l.as_str()), l);
        }
    }

    #[test]
    fn level_u8_roundtrip_and_fallback() {
        for l in [
            Level::Error,
            Level::Warn,
            Level::Info,
            Level::Debug,
            Level::Trace,
        ] {
            assert_eq!(Level::from_u8(l.as_u8()), l);
        }
        assert_eq!(Level::from_u8(9), Level::Info);
        assert_eq!(Level::from_u8(255), Level::Info);
    }

    #[test]
    fn timestamp_is_hhmmss_mmm_and_wraps_at_24h() {
        assert_eq!(format_timestamp(0), "00:00:00.000");
        assert_eq!(format_timestamp(3_661_001), "01:01:01.001");
        assert_eq!(format_timestamp(86_399_999), "23:59:59.999");
        assert_eq!(format_timestamp(86_400_000), "00:00:00.000");
    }

    #[test]
    fn formatted_line_has_timestamp_and_level_prefix_and_single_newline() {
        let line = format_line(Level::Warn, 3_661_001, "hello");
        assert_eq!(line, "[01:01:01.001][WARN] hello\n");
        assert_eq!(line.matches('\n').count(), 1);
        assert_eq!(format_raw("[STAT x]"), "[STAT x]\n");
    }

    #[test]
    fn rotate_threshold_boundaries_and_path_names() {
        assert!(!should_rotate(0, 10, 10));
        assert!(!should_rotate(5, 5, 10));
        assert!(should_rotate(5, 6, 10));
        assert!(should_rotate(u64::MAX, 1, 10)); // saturating，不能溢出成 false
        let base = Path::new("C:/logs/pc.log");
        assert_eq!(rotated_path(base, 1), PathBuf::from("C:/logs/pc.log.1"));
        assert_eq!(rotated_path(base, 3), PathBuf::from("C:/logs/pc.log.3"));
    }

    #[test]
    fn stat_line_keeps_all_phase7_fields() {
        let s = format_stat(60_000, 12, 0, 3, 4, Some(11_272_192), 1.4);
        assert!(s.starts_with("[STAT t+60s]"), "{s}");
        for field in [
            "frames=12",
            "lost=0",
            "dropped=3",
            "dropped_events=4",
            "rss=10.8MB",
            "cpu=1.4%",
        ] {
            assert!(s.contains(field), "缺字段 {field}: {s}");
        }
        let s2 = format_stat(0, 0, 0, 0, 0, None, 0.0);
        assert!(s2.contains("rss=n/a"), "{s2}");
    }

    /// 集成：写文件 → 内容可读；且重复 init 不 panic。
    /// ⚠️ 唯一会改全局 logger 的测试，用独立临时目录，其它纯逻辑测试不依赖全局状态。
    #[test]
    fn init_with_file_writes_lines_and_is_idempotent() {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "zkey-log84-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("nested").join("run.log");
        let p = path.to_string_lossy().to_string();
        assert!(init(Level::Debug, &p).is_ok(), "应自动创建父目录");
        emit(Level::Info, "info-visible");
        emit(Level::Debug, "debug-visible");
        emit_raw(Level::Info, "[STAT t+60s] frames=1");
        // 恢复成无文件，避免影响同进程其它测试 / 后续冒烟。
        assert!(init(Level::Info, "").is_ok());
        let content = fs::read_to_string(&path).expect("日志文件应存在");
        assert!(content.contains("[INFO] info-visible"), "{content}");
        assert!(content.contains("[DEBUG] debug-visible"), "{content}");
        assert!(content.contains("[STAT t+60s] frames=1"), "{content}");
        assert!(content.lines().all(|l| !l.is_empty()));
        let _ = fs::remove_dir_all(&dir);
    }

    /// 文件轮转：用极小上限连写多行，验证 `.1` 生成且 `run.log` 仍可写。
    #[test]
    fn rolling_file_creates_backup_and_keeps_writing() {
        let dir = std::env::temp_dir().join(format!(
            "zkey-rotate84-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let base = dir.join("rotate.log");
        let mut f = RollingFile::open(&base, 40).expect("打开临时日志文件");
        for i in 0..20 {
            f.write_line(&format!("line-{i:02} padding padding padding\n"));
        }
        drop(f);
        assert!(rotated_path(&base, 1).exists(), "应生成 .1 备份");
        let cur = fs::read_to_string(&base).expect("轮转后新文件仍可写");
        assert!(cur.starts_with("line-"), "{cur}");
        let _ = fs::remove_dir_all(&dir);
    }
}
