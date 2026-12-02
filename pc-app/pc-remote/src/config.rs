//! # 8.3：配置落盘（**纯逻辑**，不碰 Windows API）
//!
//! 阶段 8.3 把散落在各 crate 常量里的行为开关收敛到 `%APPDATA%\ZKey\config.toml`：
//! 解析 / 校验 / 钳位 / 序列化 / 原子写回全部在这里，且**只接收 `&Path`、只读环境变量之外
//! 的入参**，因此可 `cargo test` 跨平台跑。路径解析（`APPDATA`）与注册表开机自启留在
//! `main.rs` / `autostart.rs`（Windows 绑定层）。
//!
//! ## 三条红线
//!
//! 1. **坏文件不致命**：解析失败 / 类型错 / 值越界一律回退默认值并产出 WARN 文本，
//!    调用方打印告警后照常启动（8.2 失败回退约定）。
//! 2. **单一事实来源**：默认值全部对齐各 crate 的代码常量，`defaults_match_code_constants`
//!    单测把它们逐项锁死；`tray` / `input-hook` 各自的速度常量在 `main.rs` 的 bin 测试里
//!    断言与这里相等（防止改档位时漂移）。
//! 3. **不接线项显式告警**：`enable_consumer` 固件未实现，加载时强制回退并给 WARN；
//!    `[hotkeys]` 已接线（hotkey-config A2），非法串 / 两键同组合按项回退默认 + WARN，
//!    绝不静默生效或静默吞掉。

use hotkey::spec::{self as hotkey_spec, HotkeySpec};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 配置目录名（`%APPDATA%` 下的相对目录）。
pub const APP_DIR: &str = "ZKey";
/// 配置文件名。
pub const CONFIG_FILE: &str = "config.toml";

/// 合法的鼠标速度档位（千分之一）。⚠️ 必须与 `tray::SPEED_PRESETS` 完全一致，
/// `main.rs` 的 `speed_presets_match_config_steps` 单测锁死这一点。
pub const SPEED_STEPS: [u32; 5] = [500, 750, 1000, 1500, 2000];

/// 合法的日志级别（8.3 定义并校验；8.4 由 `logging::parse_level` 消费，非法回退 info）。
pub const LOG_LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];

// ---------------------------------------------------------------------------
// 数据结构
// ---------------------------------------------------------------------------

/// 串口 / 链路参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialCfg {
    /// 目标 USB VID（0 = 非法，回退 Espressif `0x303A`）。
    pub vid: u16,
    /// 目标 USB PID；**0 = 不校验 PID**（只按 VID 过滤，实现「COM 白名单放宽」）。
    pub pid: u16,
    pub baud: u32,
    pub heartbeat_interval_ms: u64,
    /// 必须严格大于 `heartbeat_interval_ms`，否则两者一起回退默认。
    pub heartbeat_timeout_ms: u64,
    pub max_retries: u32,
    pub retry_delay_ms: u64,
}

impl SerialCfg {
    /// `pid = 0` → `None`（只按 VID 过滤）。
    pub fn require_pid(&self) -> Option<u16> {
        if self.pid == 0 {
            None
        } else {
            Some(self.pid)
        }
    }
}

/// 输入 / 翻译参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputCfg {
    /// 捕获态屏蔽 PC 自身输入；`--no-suppress` 命令行优先级更高。
    pub suppress: bool,
    /// 鼠标速度（千分之一，1000 = 1.0x），托盘改档会写回本字段。
    pub move_scale_permille: u32,
    /// WHEEL_DELTA；**必须 > 0**，否则 `hid-translator` 会除零 panic。
    pub wheel_divisor: i32,
    pub forward_gui: bool,
    pub forward_lock: bool,
    /// 固件未实现，加载时强制回退 `false`。
    pub enable_consumer: bool,
}

/// 应用级参数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppCfg {
    /// HKCU Run 开机自启（默认关；托盘菜单可切换）。
    pub autostart: bool,
    /// 8.4 已消费：`logging::init` 的控制台级别（默认 info）。
    pub log_level: String,
    /// 8.4 已消费：日志文件路径（空 = 仅控制台；非空 = 全量写入 + 10 MiB 轮转）。
    /// 8.11：GUI 双击启动无 stdout 时，main 会把空值兜底为默认日志文件。
    pub log_file: String,
}

/// 热键配置（hotkey-config A2）：接管 / 释放两个组合。
///
/// 值类型直接复用 [`hotkey::spec::HotkeySpec`]（纯逻辑、Copy），默认值取 A1 常量。
/// 真正的运行时生效在 A3/A7 接线；本层只负责解析、校验与序列化。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeyCfg {
    /// 接管设备的组合键。
    pub capture: HotkeySpec,
    /// 释放设备的组合键。
    pub release: HotkeySpec,
}

/// 完整配置（四个分组）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppConfig {
    pub serial: SerialCfg,
    pub input: InputCfg,
    pub app: AppCfg,
    pub hotkeys: HotkeyCfg,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            serial: SerialCfg {
                vid: 0x303A,
                pid: 0x1001,
                baud: 460_800,
                heartbeat_interval_ms: 2_000,
                heartbeat_timeout_ms: 4_000,
                max_retries: 5,
                retry_delay_ms: 800,
            },
            input: InputCfg {
                suppress: true,
                move_scale_permille: 1_000,
                wheel_divisor: 120,
                forward_gui: false,
                forward_lock: true,
                enable_consumer: false,
            },
            app: AppCfg {
                autostart: false,
                log_level: "info".to_string(),
                log_file: String::new(),
            },
            hotkeys: HotkeyCfg {
                capture: hotkey_spec::DEFAULT_CAPTURE,
                release: hotkey_spec::DEFAULT_RELEASE,
            },
        }
    }
}

/// 配置层错误（只用于解析 / IO；调用方一律降级为 WARN，不向上冒泡中断启动）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// 文件读写 / 创建目录 / rename 失败。
    Io(String),
    /// TOML 语法错或字段类型错。
    Parse(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(s) => write!(f, "配置文件 IO 失败：{s}"),
            ConfigError::Parse(s) => write!(f, "配置解析失败：{s}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// `load_or_default` 的结果：配置 + 告警 + 是否刚创建了默认文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub config: AppConfig,
    pub warnings: Vec<String>,
    pub created: bool,
}

// ---------------------------------------------------------------------------
// 解析：所有字段可选，缺字段用默认值；类型错交给 serde 报错
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct RawSerial {
    vid: Option<u16>,
    pid: Option<u16>,
    baud: Option<u32>,
    heartbeat_interval_ms: Option<u64>,
    heartbeat_timeout_ms: Option<u64>,
    max_retries: Option<u32>,
    retry_delay_ms: Option<u64>,
}

#[derive(Deserialize, Default)]
struct RawInput {
    suppress: Option<bool>,
    move_scale_permille: Option<u32>,
    wheel_divisor: Option<i32>,
    forward_gui: Option<bool>,
    forward_lock: Option<bool>,
    enable_consumer: Option<bool>,
}

#[derive(Deserialize, Default)]
struct RawApp {
    autostart: Option<bool>,
    log_level: Option<String>,
    log_file: Option<String>,
}

/// `[hotkeys]` 原始字段：只收字符串，统一交给 `hotkey::spec::parse` 解析。
#[derive(Deserialize, Default)]
struct RawHotkeys {
    capture: Option<String>,
    release: Option<String>,
}

#[derive(Deserialize)]
struct RawFile {
    #[serde(default)]
    serial: RawSerial,
    #[serde(default)]
    input: RawInput,
    #[serde(default)]
    app: RawApp,
    #[serde(default)]
    hotkeys: RawHotkeys,
    /// 未知顶层键 → WARN（兼容未来字段，但让用户知道拼错了）。
    /// 实际检测走 `sanitized` 的 `toml::Value` 表；此字段只负责吃掉未知键避免解析报错。
    #[serde(flatten)]
    #[allow(dead_code)]
    extra: BTreeMap<String, toml::Value>,
}

/// 从 RawFile 组值；**单项解析失败只回退该项并产 WARN，不整体回退**（红线 1）。
fn from_raw(raw: RawFile) -> (AppConfig, Vec<String>) {
    let mut c = AppConfig::default();
    let mut warns = Vec::new();
    if let Some(v) = raw.serial.vid {
        c.serial.vid = v;
    }
    if let Some(v) = raw.serial.pid {
        c.serial.pid = v;
    }
    if let Some(v) = raw.serial.baud {
        c.serial.baud = v;
    }
    if let Some(v) = raw.serial.heartbeat_interval_ms {
        c.serial.heartbeat_interval_ms = v;
    }
    if let Some(v) = raw.serial.heartbeat_timeout_ms {
        c.serial.heartbeat_timeout_ms = v;
    }
    if let Some(v) = raw.serial.max_retries {
        c.serial.max_retries = v;
    }
    if let Some(v) = raw.serial.retry_delay_ms {
        c.serial.retry_delay_ms = v;
    }
    if let Some(v) = raw.input.suppress {
        c.input.suppress = v;
    }
    if let Some(v) = raw.input.move_scale_permille {
        c.input.move_scale_permille = v;
    }
    if let Some(v) = raw.input.wheel_divisor {
        c.input.wheel_divisor = v;
    }
    if let Some(v) = raw.input.forward_gui {
        c.input.forward_gui = v;
    }
    if let Some(v) = raw.input.forward_lock {
        c.input.forward_lock = v;
    }
    if let Some(v) = raw.input.enable_consumer {
        c.input.enable_consumer = v;
    }
    if let Some(v) = raw.app.autostart {
        c.app.autostart = v;
    }
    if let Some(v) = raw.app.log_level {
        c.app.log_level = v;
    }
    if let Some(v) = raw.app.log_file {
        c.app.log_file = v;
    }

    // [hotkeys] —— 用 A1 的 parse；解析失败只回退该项，另一项保留（不整体回退）。
    if let Some(s) = raw.hotkeys.capture {
        match hotkey_spec::parse(&s) {
            Ok(spec) => c.hotkeys.capture = spec,
            Err(e) => warns.push(format!(
                "hotkeys.capture={s:?} 解析失败（{e}），回退默认 {}",
                hotkey_spec::DEFAULT_CAPTURE
            )),
        }
    }
    if let Some(s) = raw.hotkeys.release {
        match hotkey_spec::parse(&s) {
            Ok(spec) => c.hotkeys.release = spec,
            Err(e) => warns.push(format!(
                "hotkeys.release={s:?} 解析失败（{e}），回退默认 {}",
                hotkey_spec::DEFAULT_RELEASE
            )),
        }
    }

    (c, warns)
}

impl AppConfig {
    /// 解析 TOML 文本。**缺字段用默认**；语法/类型错返回 `Err`（由 `sanitized` 回退）。
    ///
    /// 返回值中的 `Vec<String>` 是**按项解析失败**的告警（目前只有 `[hotkeys]` 两个字符串）：
    /// 单项失败已在 [`from_raw`] 中回退对应默认值，调用方打印这些 WARN 即可，不整体回退。
    /// 注意：本函数只做「解析 + 组值」，**不做钳位**；调用方应继续调 [`validate`]。
    pub fn from_toml(text: &str) -> Result<(Self, Vec<String>), ConfigError> {
        let raw: RawFile = toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        Ok(from_raw(raw))
    }

    /// 把「不接线项 / 未知键」转成 WARN，并钳位非法值。
    pub fn validate(&mut self) -> Vec<String> {
        let mut w = Vec::new();
        let d = AppConfig::default();

        // ---- [serial] ----
        if self.serial.vid == 0 {
            self.serial.vid = d.serial.vid;
            w.push("serial.vid=0 非法，回退 0x303A".to_string());
        }
        if self.serial.baud == 0 {
            self.serial.baud = d.serial.baud;
            w.push("serial.baud=0 非法，回退 460800".to_string());
        }
        let hb_bad = self.serial.heartbeat_interval_ms == 0
            || self.serial.heartbeat_timeout_ms <= self.serial.heartbeat_interval_ms
            || self.serial.heartbeat_interval_ms > 60_000
            || self.serial.heartbeat_timeout_ms > 600_000;
        if hb_bad {
            w.push(format!(
                "心跳参数非法（interval={} timeout={}，要求 0 < interval <= 60000 且 timeout > interval），回退 {}/{}",
                self.serial.heartbeat_interval_ms,
                self.serial.heartbeat_timeout_ms,
                d.serial.heartbeat_interval_ms,
                d.serial.heartbeat_timeout_ms
            ));
            self.serial.heartbeat_interval_ms = d.serial.heartbeat_interval_ms;
            self.serial.heartbeat_timeout_ms = d.serial.heartbeat_timeout_ms;
        }
        if self.serial.max_retries > 100 {
            w.push("serial.max_retries > 100，钳到 100".to_string());
            self.serial.max_retries = 100;
        }
        if self.serial.retry_delay_ms > 60_000 {
            w.push("serial.retry_delay_ms > 60000，钳到 60000".to_string());
            self.serial.retry_delay_ms = 60_000;
        }

        // ---- [input] ----
        if !SPEED_STEPS.contains(&self.input.move_scale_permille) {
            let old = self.input.move_scale_permille;
            let fixed = nearest_speed(old);
            w.push(format!(
                "input.move_scale_permille={old} 不在 5 档内，钳到最近档 {fixed}"
            ));
            self.input.move_scale_permille = fixed;
        }
        if self.input.wheel_divisor <= 0 {
            w.push(format!(
                "input.wheel_divisor={} 非正（会导致除零），回退 120",
                self.input.wheel_divisor
            ));
            self.input.wheel_divisor = d.input.wheel_divisor;
        }
        if self.input.enable_consumer {
            w.push("input.enable_consumer=true 但固件未实现 CONSUMER，强制回退 false（见 8.9）".to_string());
            self.input.enable_consumer = false;
        }

        // ---- [app] ----
        if !LOG_LEVELS.contains(&self.app.log_level.as_str()) {
            w.push(format!(
                "app.log_level={:?} 非法，回退 \"info\"",
                self.app.log_level
            ));
            self.app.log_level = d.app.log_level;
        }

        // ---- [hotkeys] ----
        // 数值层面的非法 spec（手改配置 / 未来扩展绕过 parse 时兜底）→ 单项回退默认。
        for (name, cur, default) in [
            ("capture", self.hotkeys.capture, d.hotkeys.capture),
            ("release", self.hotkeys.release, d.hotkeys.release),
        ] {
            if cur.mods & !hotkey_spec::ALL != 0 || !hotkey_spec::is_valid_primary(cur.vk) {
                w.push(format!(
                    "hotkeys.{name}={cur} 非法（mods/vk 越界），回退默认 {default}"
                ));
                if name == "capture" {
                    self.hotkeys.capture = default;
                } else {
                    self.hotkeys.release = default;
                }
            }
        }
        // 两键同组合 → 退 release；若 capture 恰等于默认 release，则 capture 也退默认。
        if self.hotkeys.capture.conflicts_with(&self.hotkeys.release) {
            w.push(format!(
                "hotkeys.capture 与 release 相同（{}），release 回退默认 {}",
                self.hotkeys.capture, d.hotkeys.release
            ));
            self.hotkeys.release = d.hotkeys.release;
            if self.hotkeys.capture.conflicts_with(&self.hotkeys.release) {
                w.push(format!(
                    "hotkeys.capture={} 与回退后的 release 仍相同，capture 也回退默认 {}",
                    self.hotkeys.capture, d.hotkeys.capture
                ));
                self.hotkeys.capture = d.hotkeys.capture;
            }
        }

        w
    }

    /// 坏文件 → 默认值 + WARN 列表；好文件 → 配置 + 校验 WARN 列表。
    pub fn sanitized(text: &str) -> (Self, Vec<String>) {
        let mut warns = Vec::new();
        let mut cfg = match Self::from_toml(text) {
            Ok((c, parse_warns)) => {
                warns.extend(parse_warns);
                c
            }
            Err(e) => {
                warns.push(format!("{e}；本次整体回退默认配置"));
                AppConfig::default()
            }
        };
        if let Ok(raw) = toml::from_str::<toml::Value>(text) {
            if let Some(table) = raw.as_table() {
                for k in table.keys() {
                    if !matches!(k.as_str(), "serial" | "input" | "app" | "hotkeys") {
                        warns.push(format!("未知配置段 [{k}] 已忽略"));
                    }
                }
            }
        }
        warns.extend(cfg.validate());
        (cfg, warns)
    }

    /// 生成完整配置文本（带注释模板）。
    ///
    /// ⚠️ 写回是「全量规范化」：用户手写注释不会被逐字保留，但模板自带的标准注释会保留。
    /// 这是刻意取舍——逐行替换容易在坏 TOML / 缺段时写坏文件，而规范化后必然可解析。
    pub fn to_toml(&self) -> String {
        let s = &self.serial;
        let i = &self.input;
        let a = &self.app;
        let h = &self.hotkeys;
        format!(
            "# ZKey 配置（由 zkey 自动生成；全部字段可省略，缺字段用默认值）\n\
             # 非法值会被钳位并打印 WARN；文件损坏则整体回退默认。改档位会规范化重写本文件。\n\
             \n\
             [serial]\n\
             vid                     = 0x{vid:04X}   # Espressif；仅按 VID/PID 枚举，不用手填 COM 号\n\
             pid                     = 0x{pid:04X}   # 0 = 不校验 PID（COM 白名单放宽）\n\
             baud                    = {baud}   # USB CDC 实际忽略，保持与烧录一致\n\
             heartbeat_interval_ms   = {hb_i}     # PING 周期\n\
             heartbeat_timeout_ms    = {hb_t}     # 必须 > interval，否则回退 2000/4000\n\
             max_retries             = {retries}        # 连续打开失败上限\n\
             retry_delay_ms          = {delay}      # 线性退避基值\n\
             \n\
             [input]\n\
             suppress                = {suppress}     # 捕获态屏蔽 PC 自身输入；--no-suppress 命令行优先\n\
             move_scale_permille     = {speed}     # 鼠标速度 500/750/1000/1500/2000，托盘改档会写回\n\
             wheel_divisor           = {wheel}      # WHEEL_DELTA；必须 > 0\n\
             forward_gui             = {gui}    # Win 键默认不转发\n\
             forward_lock            = {lock}     # Caps/Num/Scroll 转发\n\
             enable_consumer         = false    # 固件未实现；加载时强制回退 false + WARN\n\
             \n\
             [hotkeys]\n\
             capture                 = {cap}   # 接管设备热键；托盘「热键设置」弹窗改键会写回本文件\n\
             release                 = {rel}   # 释放设备热键\n\
             \n\
             [app]\n\
             autostart               = {autostart}    # HKCU Run 项，默认关；托盘菜单可切换\n\
             log_level               = {level}   # error|warn|info|debug|trace（默认 info，控制台分级）\n\
             log_file                = {file}     # 空 = 仅控制台（8.11 双击无控制台时自动落 zkey.log）；非空 = 全量写文件 + 10MiB 轮转 x3\n",
            vid = s.vid,
            pid = s.pid,
            baud = s.baud,
            hb_i = s.heartbeat_interval_ms,
            hb_t = s.heartbeat_timeout_ms,
            retries = s.max_retries,
            delay = s.retry_delay_ms,
            suppress = i.suppress,
            speed = i.move_scale_permille,
            wheel = i.wheel_divisor,
            gui = i.forward_gui,
            lock = i.forward_lock,
            autostart = a.autostart,
            level = toml_quote(&a.log_level),
            file = toml_quote(&a.log_file),
            cap = toml_quote(&h.capture.to_string()),
            rel = toml_quote(&h.release.to_string()),
        )
    }
}

/// 钳到最近速度档（距离相同时取较慢档，手感更安全）。
pub fn nearest_speed(permille: u32) -> u32 {
    SPEED_STEPS
        .iter()
        .copied()
        .min_by_key(|p| p.abs_diff(permille))
        .unwrap_or(1_000)
}

/// TOML 基本字符串转义（只处理引号 / 反斜杠 / 常见控制字符）。
fn toml_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// 文件 IO：原子写回 + 首启生成默认文件
// ---------------------------------------------------------------------------

/// 在给定基目录下拼出配置路径（纯函数，便于单测路径解析）。
pub fn path_under(base: &Path) -> PathBuf {
    base.join(APP_DIR).join(CONFIG_FILE)
}

/// 原子写：写同目录临时文件 → `flush + sync_all` → `rename` 覆盖。
///
/// Windows 上目标已存在时个别文件系统会拒绝 `rename`，故回退一次「删旧再改名」；
/// 任何失败都清理临时文件并返回 `Err`，由调用方只打 WARN（绝不中断运行）。
pub fn write_atomic(path: &Path, text: &str) -> Result<(), ConfigError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| ConfigError::Io(e.to_string()))?;
    let name = path
        .file_name()
        .map(|n| format!("{}.tmp", n.to_string_lossy()))
        .unwrap_or_else(|| "config.toml.tmp".to_string());
    let tmp = parent.join(name);

    let result = (|| -> Result<(), ConfigError> {
        {
            let mut f = fs::File::create(&tmp).map_err(|e| ConfigError::Io(e.to_string()))?;
            f.write_all(text.as_bytes())
                .map_err(|e| ConfigError::Io(e.to_string()))?;
            f.flush().map_err(|e| ConfigError::Io(e.to_string()))?;
            f.sync_all().map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path).map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// 保存完整配置（托盘改速度 / 切换开机自启时调用）。
pub fn save(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
    write_atomic(path, &cfg.to_toml())
}

/// 启动时加载：文件不存在则写一份默认模板；读失败 / 解析失败则回退默认 + WARN。
pub fn load_or_default(path: &Path) -> Loaded {
    match fs::read_to_string(path) {
        Ok(text) => {
            let (config, warnings) = AppConfig::sanitized(&text);
            Loaded { config, warnings, created: false }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let cfg = AppConfig::default();
            let mut warnings = Vec::new();
            let created = match write_atomic(path, &cfg.to_toml()) {
                Ok(()) => true,
                Err(err) => {
                    warnings.push(format!(
                        "首次运行写入默认配置失败（{err}）；本次使用内存默认值，运行不受影响"
                    ));
                    false
                }
            };
            Loaded { config: cfg, warnings, created }
        }
        Err(e) => Loaded {
            config: AppConfig::default(),
            warnings: vec![format!("读取配置文件失败（{e}）；本次回退默认配置")],
            created: false,
        },
    }
}

// ===================== 8.3 单测（本组 18 例） =====================
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static UNIQUE: AtomicU32 = AtomicU32::new(0);

    fn temp_path(tag: &str) -> PathBuf {
        let n = UNIQUE.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("zkey-cfg-{tag}-{}-{nanos}-{n}", std::process::id()))
            .join("nested")
            .join(CONFIG_FILE)
    }

    fn cleanup(p: &Path) {
        if let Some(dir) = p.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// 1) 默认值必须与各 crate 的代码常量逐项一致（单一事实来源回归）。
    #[test]
    fn defaults_match_code_constants() {
        let c = AppConfig::default();
        assert_eq!(c.serial.vid, serial_com::filter::VID_ESPRESSIF);
        assert_eq!(c.serial.pid, serial_com::filter::PID_ESP32C3_USB);
        assert_eq!(c.serial.baud, serial_com::port::DEFAULT_BAUD);
        assert_eq!(
            c.serial.heartbeat_interval_ms,
            serial_com::heartbeat::Heartbeat::DEFAULT_INTERVAL_MS
        );
        assert_eq!(
            c.serial.heartbeat_timeout_ms,
            serial_com::heartbeat::Heartbeat::DEFAULT_TIMEOUT_MS
        );
        assert_eq!(c.serial.max_retries as usize, crate::serial_worker::DEFAULT_MAX_RETRIES);
        assert_eq!(
            c.serial.retry_delay_ms,
            crate::serial_worker::DEFAULT_RETRY_DELAY_MS
        );
        let t = hid_translator::Config::default();
        assert_eq!(c.input.wheel_divisor, t.wheel_divisor);
        assert_eq!(c.input.forward_gui, t.forward_gui);
        assert_eq!(c.input.forward_lock, t.forward_lock);
        assert_eq!(c.input.enable_consumer, t.enable_consumer);
        assert_eq!(c.input.move_scale_permille, input_hook::DEFAULT_MOVE_SCALE_PERMILLE);
        assert_eq!(c.input.move_scale_permille, tray::DEFAULT_SPEED_PERMILLE);
        assert!(c.input.suppress, "产品默认必须屏蔽 PC 输入");
        assert!(!c.app.autostart, "开机自启默认关");
        assert_eq!(c.app.log_level, "info");
        assert!(c.app.log_file.is_empty());
        assert_eq!(c.hotkeys.capture, hotkey_spec::DEFAULT_CAPTURE);
        assert_eq!(c.hotkeys.release, hotkey_spec::DEFAULT_RELEASE);
        assert_eq!(c.hotkeys.capture.to_string(), "Alt+Shift+Z");
        assert_eq!(c.hotkeys.release.to_string(), "Alt+Shift+Q");
    }

    /// 2) 空文本 = 全默认，且无告警。
    #[test]
    fn empty_text_yields_defaults() {
        let (c, w) = AppConfig::sanitized("");
        assert_eq!(c, AppConfig::default());
        assert!(w.is_empty(), "空文本不该有告警：{w:?}");
    }

    /// 3) 只给一个字段，其余补默认。
    #[test]
    fn partial_config_fills_missing_fields() {
        let (c, w) = AppConfig::sanitized("[input]\nsuppress = false\n");
        assert!(!c.input.suppress);
        assert_eq!(c.input.move_scale_permille, 1000);
        assert_eq!(c.serial.baud, 460_800);
        assert!(w.is_empty());
    }

    /// 4) 坏 TOML → 默认 + WARN。
    #[test]
    fn broken_toml_falls_back_and_warns() {
        let (c, w) = AppConfig::sanitized("[serial\nvid = 0x303A");
        assert_eq!(c, AppConfig::default());
        assert!(w.iter().any(|s| s.contains("解析失败")), "{w:?}");
        assert!(w.iter().any(|s| s.contains("回退默认")), "{w:?}");
    }

    /// 5) 类型错（波特率写成字符串）→ 默认 + WARN；不会 panic。
    #[test]
    fn type_error_falls_back_and_warns() {
        let (c, w) = AppConfig::sanitized("[serial]\nbaud = \"fast\"\n");
        assert_eq!(c, AppConfig::default());
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("解析失败"));
    }

    /// 6) timeout <= interval → 两者一起回退 2000/4000 + WARN。
    #[test]
    fn heartbeat_invariant_resets_both() {
        for (i, t) in [(2000, 2000), (5000, 1000), (0, 4000)] {
            let text = format!("[serial]\nheartbeat_interval_ms = {i}\nheartbeat_timeout_ms = {t}\n");
            let (c, w) = AppConfig::sanitized(&text);
            assert_eq!(c.serial.heartbeat_interval_ms, 2000, "i={i} t={t}");
            assert_eq!(c.serial.heartbeat_timeout_ms, 4000, "i={i} t={t}");
            assert!(w.iter().any(|s| s.contains("心跳参数非法")), "{w:?}");
        }
        // 合法自定义值保留
        let (c, _) = AppConfig::sanitized(
            "[serial]\nheartbeat_interval_ms = 500\nheartbeat_timeout_ms = 1000\n",
        );
        assert_eq!(c.serial.heartbeat_interval_ms, 500);
        assert_eq!(c.serial.heartbeat_timeout_ms, 1000);
    }

    /// 7) pid=0 → require_pid=None（只按 VID 过滤），非零 → Some。
    #[test]
    fn pid_zero_means_no_pid_filter() {
        let mut c = AppConfig::default();
        assert_eq!(c.serial.require_pid(), Some(0x1001));
        c.serial.pid = 0;
        assert_eq!(c.serial.require_pid(), None);
    }

    /// 8) 非法速度钳到最近档（含 0 / 超大 / 中间值），且给 WARN。
    #[test]
    fn illegal_speed_clamps_to_nearest_preset() {
        for (bad, want) in [(0, 500), (600, 500), (800, 750), (1234, 1000), (1400, 1500), (99999, 2000)] {
            let text = format!("[input]\nmove_scale_permille = {bad}\n");
            let (c, w) = AppConfig::sanitized(&text);
            assert_eq!(c.input.move_scale_permille, want, "bad={bad}");
            assert!(w.iter().any(|s| s.contains("不在 5 档内")), "bad={bad}: {w:?}");
        }
        assert_eq!(nearest_speed(1000), 1000);
    }

    /// 9) 5 档 id ↔ 值往返：每档写进 TOML 再读回不变。
    #[test]
    fn speed_steps_roundtrip_in_toml() {
        for p in SPEED_STEPS {
            let mut c = AppConfig::default();
            c.input.move_scale_permille = p;
            let (back, w) = AppConfig::sanitized(&c.to_toml());
            assert_eq!(back, c, "p={p}: {w:?}");
            assert!(w.is_empty(), "p={p} 不该有告警：{w:?}");
        }
    }

    /// 10) enable_consumer=true 强制回退 false + WARN。
    #[test]
    fn enable_consumer_forced_off_with_warn() {
        let (c, w) = AppConfig::sanitized("[input]\nenable_consumer = true\n");
        assert!(!c.input.enable_consumer);
        assert!(w.iter().any(|s| s.contains("固件未实现")), "{w:?}");
    }

    /// 11) wheel_divisor <= 0 回退 120（防除零 panic）。
    #[test]
    fn wheel_divisor_nonpositive_resets() {
        for bad in [0, -1, -120] {
            let (c, w) = AppConfig::sanitized(&format!("[input]\nwheel_divisor = {bad}\n"));
            assert_eq!(c.input.wheel_divisor, 120, "bad={bad}");
            assert!(w.iter().any(|s| s.contains("除零")), "{w:?}");
        }
    }

    /// 12) 非法 log_level 回退 info；合法值保留。
    #[test]
    fn bad_log_level_resets() {
        let (c, w) = AppConfig::sanitized("[app]\nlog_level = \"verbose\"\n");
        assert_eq!(c.app.log_level, "info");
        assert_eq!(w.len(), 1);
        let (c2, w2) = AppConfig::sanitized("[app]\nlog_level = \"debug\"\n");
        assert_eq!(c2.app.log_level, "debug");
        assert!(w2.is_empty());
    }

    /// 13) [hotkeys] 合法串被真正解析（不再"v1 不开放"），未知段仍 WARN。
    #[test]
    fn hotkeys_parsed_and_unknown_sections_warn() {
        let (c, w) = AppConfig::sanitized(
            "[hotkeys]\ncapture = \"Ctrl+Alt+Shift+K\"\n[typo]\nx = 1\n",
        );
        assert_eq!(
            c.hotkeys.capture,
            hotkey_spec::parse("Ctrl+Alt+Shift+K").unwrap()
        );
        assert_eq!(c.hotkeys.release, hotkey_spec::DEFAULT_RELEASE);
        assert!(!w.iter().any(|s| s.contains("不开放")), "{w:?}");
        assert!(w.iter().any(|s| s.contains("未知配置段")), "{w:?}");
    }

    /// 14) 全字段自定义值 → to_toml → sanitized 无损往返（含字符串转义）。
    #[test]
    fn to_toml_from_toml_roundtrip_all_fields() {
        let mut c = AppConfig::default();
        c.serial.vid = 0x1A86;
        c.serial.pid = 0;
        c.serial.baud = 115_200;
        c.serial.heartbeat_interval_ms = 1_000;
        c.serial.heartbeat_timeout_ms = 3_000;
        c.serial.max_retries = 2;
        c.serial.retry_delay_ms = 250;
        c.input.suppress = false;
        c.input.move_scale_permille = 1_500;
        c.input.wheel_divisor = 100;
        c.input.forward_gui = true;
        c.input.forward_lock = false;
        c.app.autostart = true;
        c.app.log_level = "trace".to_string();
        c.app.log_file = "C:\\logs\\pc \"remote\".log".to_string();
        c.hotkeys.capture = hotkey_spec::parse("Ctrl+Alt+Shift+K").unwrap();
        c.hotkeys.release = hotkey_spec::parse("Alt+Q").unwrap();
        let text = c.to_toml();
        let (back, w) = AppConfig::sanitized(&text);
        assert_eq!(back, c, "w={w:?}\ntext={text}");
        assert!(w.is_empty(), "往返不该有告警：{w:?}");
    }

    /// 15) 原子写：自动建父目录、可覆盖已有文件、内容与目标一致且无残留 tmp。
    #[test]
    fn write_atomic_creates_parent_and_overwrites() {
        let p = temp_path("atomic");
        cleanup(&p);
        write_atomic(&p, "first").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "first");
        write_atomic(&p, "second").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "second");
        assert!(!p.with_file_name("config.toml.tmp").exists(), "临时文件应被清理");
        cleanup(&p);
    }

    /// 16) 首启：文件不存在 → 创建默认模板 + created=true，且模板可解析回默认值。
    #[test]
    fn load_or_default_creates_file_on_first_run() {
        let p = temp_path("first");
        cleanup(&p);
        let loaded = load_or_default(&p);
        assert!(loaded.created);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config, AppConfig::default());
        let (back, w) = AppConfig::sanitized(&fs::read_to_string(&p).unwrap());
        assert_eq!(back, AppConfig::default());
        assert!(w.is_empty(), "{w:?}");
        cleanup(&p);
    }

    /// 17) 坏文件 → 默认 + WARN，且**不覆盖**用户文件（等用户自己修）。
    #[test]
    fn bad_file_loads_defaults_without_overwriting() {
        let p = temp_path("bad");
        cleanup(&p);
        write_atomic(&p, "[broken").unwrap();
        let loaded = load_or_default(&p);
        assert!(!loaded.created);
        assert_eq!(loaded.config, AppConfig::default());
        assert!(!loaded.warnings.is_empty());
        assert_eq!(fs::read_to_string(&p).unwrap(), "[broken");
        cleanup(&p);
    }

    /// 18) 路径拼接与 save 写回：修改速度 → save → 重新 load 仍是新档位。
    #[test]
    fn path_under_and_save_persists_speed() {
        let base = Path::new("C:/Users/test/AppData/Roaming");
        assert_eq!(path_under(base), base.join(APP_DIR).join(CONFIG_FILE));
        let p = temp_path("persist");
        cleanup(&p);
        let mut c = AppConfig::default();
        load_or_default(&p);
        c.input.move_scale_permille = 2_000;
        save(&p, &c).unwrap();
        let loaded = load_or_default(&p);
        assert!(!loaded.created);
        assert_eq!(loaded.config.input.move_scale_permille, 2_000);
        assert!(loaded.warnings.is_empty());
        cleanup(&p);
    }

    // ---------- hotkey-config A2：[hotkeys] 真实接线（8 例） ----------

    /// 19) 合法自定义串：解析 + to_toml + 回读无损，且无 WARN。
    #[test]
    fn hotkeys_custom_strings_roundtrip() {
        let (c, w) = AppConfig::sanitized(
            "[hotkeys]\ncapture = \"Ctrl+Alt+Shift+K\"\nrelease = \"Ctrl+Alt+Shift+J\"\n",
        );
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.hotkeys.capture.to_string(), "Ctrl+Alt+Shift+K");
        assert_eq!(c.hotkeys.release.to_string(), "Ctrl+Alt+Shift+J");
        let (back, w2) = AppConfig::sanitized(&c.to_toml());
        assert_eq!(back.hotkeys, c.hotkeys, "w2={w2:?}");
        assert!(w2.is_empty(), "{w2:?}");
    }

    /// 20) 非法串只回退该项：capture 坏 → 默认；release 好 → 保留（不整体回退）。
    #[test]
    fn hotkeys_bad_string_falls_back_only_that_item() {
        let (c, w) = AppConfig::sanitized(
            "[hotkeys]\ncapture = \"Ctrl+Shift\"\nrelease = \"Alt+Shift+J\"\n",
        );
        assert_eq!(c.hotkeys.capture, hotkey_spec::DEFAULT_CAPTURE);
        assert_eq!(c.hotkeys.release.to_string(), "Alt+Shift+J");
        assert!(
            w.iter()
                .any(|s| s.contains("hotkeys.capture") && s.contains("回退默认")),
            "{w:?}"
        );
        assert!(!w.iter().any(|s| s.contains("整体回退")), "{w:?}");
    }

    /// 21) 两项同组合（大小写/顺序归一后相同）→ release 回退默认 + WARN。
    #[test]
    fn hotkeys_same_combo_falls_back_release() {
        let (c, w) = AppConfig::sanitized(
            "[hotkeys]\ncapture = \"Alt+Shift+Z\"\nrelease = \"alt+shift+z\"\n",
        );
        assert_eq!(c.hotkeys.capture, hotkey_spec::DEFAULT_CAPTURE);
        assert_eq!(c.hotkeys.release, hotkey_spec::DEFAULT_RELEASE);
        assert!(
            w.iter().any(|s| s.contains("相同") && s.contains("release")),
            "{w:?}"
        );
    }

    /// 22) capture 恰等于默认 release 且两者相同 → 双双回退，最终仍不冲突。
    #[test]
    fn hotkeys_capture_equals_default_release_resets_both() {
        let (c, w) = AppConfig::sanitized(
            "[hotkeys]\ncapture = \"Alt+Shift+Q\"\nrelease = \"Alt+Shift+Q\"\n",
        );
        assert_eq!(c.hotkeys.capture, hotkey_spec::DEFAULT_CAPTURE);
        assert_eq!(c.hotkeys.release, hotkey_spec::DEFAULT_RELEASE);
        assert!(!c.hotkeys.capture.conflicts_with(&c.hotkeys.release));
        assert!(w.len() >= 2, "{w:?}");
        assert!(w.iter().any(|s| s.contains("capture 也回退默认")), "{w:?}");
    }

    /// 23) 默认 TOML 里 [hotkeys] 未注释，且回读无 WARN。
    #[test]
    fn default_toml_has_uncommented_hotkeys() {
        let text = AppConfig::default().to_toml();
        assert!(text.contains("[hotkeys]"), "{text}");
        assert!(text.contains("\"Alt+Shift+Z\""), "{text}");
        assert!(text.contains("\"Alt+Shift+Q\""), "{text}");
        assert!(!text.contains("# [hotkeys]"), "{text}");
        let (back, w) = AppConfig::sanitized(&text);
        assert_eq!(back, AppConfig::default(), "w={w:?}\n{text}");
        assert!(w.is_empty(), "{w:?}");
    }

    /// 24) 含 [hotkeys] 的坏 TOML 仍整体回退 + WARN。
    #[test]
    fn hotkeys_bad_toml_still_falls_back() {
        let (c, w) = AppConfig::sanitized("[hotkeys\ncapture = \"Alt+Z\"\n");
        assert_eq!(c, AppConfig::default());
        assert!(w.iter().any(|s| s.contains("整体回退")), "{w:?}");
    }

    /// 25) Esc / 纯修饰键被 A1 的 parse 拒绝并按项回退。
    #[test]
    fn hotkeys_esc_and_modifier_only_rejected() {
        let (c, w) = AppConfig::sanitized(
            "[hotkeys]\ncapture = \"Alt+Esc\"\nrelease = \"Ctrl+Shift\"\n",
        );
        assert_eq!(c, AppConfig::default());
        assert!(w.iter().any(|s| s.contains("Esc")), "{w:?}");
        assert!(w.iter().any(|s| s.contains("缺少主键")), "{w:?}");
    }

    /// 26) 数值越界的 spec（手改/未来扩展绕过 parse）在 validate 里兜底回退。
    #[test]
    fn hotkeys_out_of_range_spec_falls_back() {
        let mut c = AppConfig::default();
        c.hotkeys.capture = HotkeySpec {
            mods: hotkey_spec::ALL | 0x40,
            vk: 0x5A,
        };
        let w = c.validate();
        assert_eq!(c.hotkeys.capture, hotkey_spec::DEFAULT_CAPTURE);
        assert!(w.iter().any(|s| s.contains("越界")), "{w:?}");
    }
}
