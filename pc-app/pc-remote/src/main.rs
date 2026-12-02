// 8.11：release 构建声明为 GUI 子系统（PE Subsystem=2）→ 双击 / 开机自启不再由
// Windows 自动创建控制台窗口。debug 构建保留控制台，验收与 harness 仍能直接看日志。
// 注意：GUI 子系统只是「不自动建控制台」，显式重定向的 stdout（终端里运行、
// `> log 2>&1`）依然有效；见 ensure_output_channel() / 文件日志兜底。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! pc-remote —— **单一消息循环**编排全局 → `zkey.exe`（阶段 7.6）。
//!
//! 一条主循环把几条输入源串起来（plan §7 的「单一消息循环 + 单一写者」）：
//!
//! ```text
//!   托盘泵（PeekMessageW，非阻塞）  ─┐
//!   托盘菜单/双击 → TrayAction      ─┤
//!   串口线程 → AppEvent + 句柄移交  ─┼→ Runtime::handle → 兑现 Effects → Host（写串口/刷新托盘）
//!   串口读（bytes_to_read>0 才读）  ─┤
//!   心跳 PING / 超时                 ─┘
//! ```
//!
//! - `Machine` / `Translator` / 串口写句柄**只在主线程**；后台线程只投事件（7.7 接钩子/热键）。
//! - 退出走 [`shutdown_plan`]：`RELEASE_ALL` 必须在关串口**之前**发出（防手机端卡键）。
//!
//! 用法：`cargo run -p pc-remote [--secs N] [--no-suppress] [--config <path>] [--log-level <level>] [--log-file <path>]`。
//! `--secs` 仅冒烟用，N 秒后走优雅退出路径；`--version` / `--help` 在加载配置前提前退出。
//! 配置契约见 `docs/phase8.md` 附 4。

use std::env;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use hid_translator::Config as TranslatorConfig;
use hotkey::spec::HotkeySpec;
use pc_remote::config::{self, AppConfig};
use pc_remote::logging::{self, Level};
use pc_remote::{
    log_debug, log_error, log_info, log_trace, log_warn,
};
use pc_remote::runtime::{
    should_ignore_heartbeat_timeout, shutdown_plan, AppEvent, Host, Outcome, Runtime, ShutdownStep,
};
use pc_remote::serial_worker::{self, RxStatus, SerialIo, WorkerConfig, WriteStatus};
use serial_com::heartbeat::Heartbeat;
use serial_com::link::LinkEvent;
use serial_protocol::Encoded;
use state_machine::{Effect, TrayState};
use tray::{Tray, TrayAction};

/// 7.7：LL 钩子桥 + 全局热键线程（投 `AppEvent` 到主循环）。
mod hooks;
use hooks::DropCounter;

/// 8.3：开机自启（HKCU Run）的 Windows 绑定层。
mod autostart;

/// hotkey-config A5：采键弹窗的纯逻辑状态机（跨平台可测）。
mod hotkey_capture;

/// hotkey-config A5：采键弹窗的 Win32 绑定层（独立线程，不碰主线程 Tray）。
#[cfg(windows)]
mod hotkey_dialog;

/// 主循环轮询间隔（毫秒）。2ms ≈ 500Hz：鼠标手感够，CPU 占用可接受（阶段 8 再改事件驱动）。
const POLL_MS: u64 = 2;

/// 真实宿主：把 `Runtime` 的意图落到串口 + 托盘 + 捕获态原子位。
///
/// ⚠️ `capturing` 是给 **钩子线程**（7.7）读的快照；`Host::set_hooks` 只更新这个原子位——
/// 钩子常驻不装卸，`EnableHooks/DisableHooks` 在阶段 7 简化为「写帧门控」。
struct RealHost<'a> {
    io: SerialIo,
    tray: &'a mut Tray,
    capturing: Arc<AtomicBool>,
    /// 阶段 8：鼠标速度（千分之一）**共享句柄** —— 托盘菜单写、钩子线程读。
    move_scale: Arc<AtomicU32>,
    frames: u64,
    lost_writes: u64,
    /// 写出时发现的断线：主循环统一处理（避免在 `Host` 里重入重连逻辑）。
    link_lost: bool,
}

impl RealHost<'_> {
    /// 非阻塞 Win32 泵（`tray-icon` 要求创建图标的线程有事件循环）。
    fn pump_tray(&mut self) {
        self.tray.pump_once();
    }
    fn poll_tray(&mut self) -> Vec<TrayAction> {
        self.tray.poll_actions()
    }
    /// 阶段 8：托盘菜单改鼠标速度 —— 写共享原子量（钩子线程读取）+ 刷新菜单勾选。
    fn set_move_scale(&mut self, permille: u32) {
        self.move_scale.store(permille, Ordering::Relaxed);
        self.tray.set_move_scale(permille);
    }
}

impl Host for RealHost<'_> {
    fn write_frame(&mut self, f: &Encoded) {
        self.frames += 1;
        if let WriteStatus::Lost = self.io.write_frame(f) {
            self.lost_writes += 1;
            self.link_lost = true;
        }
    }
    fn set_hooks(&mut self, on: bool) {
        self.capturing.store(on, Ordering::Relaxed);
    }
    fn update_tray(&mut self, s: TrayState) {
        self.tray.set_state(s);
    }
    fn heartbeat(&mut self, on: bool) {
        // DEBUG：8.4 映射表（心跳每次开始/停止都打会淹没启动/退出摘要）。
        log_debug!("[HB] beat {}", if on { "start" } else { "stop" });
    }
    /// 8.2：把状态机的每个 Effect 落到日志 —— 8.1 真机时 `DisableHooks` /
    /// `ResetTranslator` / `SendReleaseAll` / `UpdateTray` 全都不可见，A 场景判据只能靠单测。
    /// 8.4 收编为 **INFO**：默认级别下 A/E 场景的清槽帧 / 状态迁移判据必须可读。
    fn on_effect(&mut self, e: Effect) {
        log_info!("[EFFECT] {e:?}");
    }
}

/// 8.6：版本行在编译期固化 —— 版本号来自 workspace，构建日期来自 `build.rs`
/// （UTC 天数 → 公历，`SOURCE_DATE_EPOCH` 可覆盖以便可复现构建）。
const VERSION_LINE: &str = concat!(
    "zkey ",
    env!("CARGO_PKG_VERSION"),
    " (build ",
    env!("BUILD_DATE"),
    ", windows-x86_64)"
);

/// `--help` 正文：只列**当前真实支持**的开关，避免文档与实现漂移。
/// 8.4 起 `--log-level` / `--log-file` 是真正生效的日志配置（不再只覆盖配置值）。
const HELP_BODY: &str = "\
用法: zkey.exe [选项] [秒数]

把本机键盘/鼠标经 USB 串口与 ESP32-C3 BLE HID 转发给手机（ZKey）。
无参数时托盘常驻；右键托盘图标可接管/释放、改鼠标速度、切换开机自启、退出。

选项:
  --secs N             N 秒后走优雅退出路径（冒烟/自动化用；也可直接写裸数字 N）
  --no-suppress        不屏蔽 PC 本机输入（交互式验收用；默认按配置文件屏蔽）
  --config <path>      指定配置文件路径（默认 %APPDATA%\\ZKey\\config.toml）
  --log-level <level>  error|warn|info|debug|trace（默认 info；覆盖 [app] log_level）
  --log-file <path>    同时写日志文件（全量至 trace，10 MiB 轮转保留 3 份；空 = 仅控制台）
  --version, -V        输出版本号与构建日期后退出
  --help, -h           输出本帮助后退出

热键: Alt+Shift+Z 接管手机 / Alt+Shift+Q 释放控制（默认；可在托盘「热键设置」中改键）
配置: 首次启动自动生成模板；坏文件回退默认值并打印 WARN，不覆盖坏文件
日志: 控制台按 --log-level 过滤；配了 --log-file 时文件始终记录全量供排障
GUI : 双击启动不弹终端；此时若未配 --log-file，日志自动写 %APPDATA%\\ZKey\\zkey.log
      --version / --help 请在终端（cmd / PowerShell）中运行才可见
";

/// 8.6：早期退出动作（纯分类，便于单测；真正打印只在 `run_early_action`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EarlyAction {
    Run,
    ShowVersion,
    ShowHelp,
}

fn classify_early_args(args: &[String]) -> EarlyAction {
    if args.iter().any(|a| a == "--version" || a == "-V") {
        return EarlyAction::ShowVersion;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        return EarlyAction::ShowHelp;
    }
    EarlyAction::Run
}

fn help_text() -> String {
    format!("{VERSION_LINE}\n\n{HELP_BODY}")
}

/// 返回 `true` 表示已处理并在 `main` 里提前返回（**不加载配置、不开串口、不建托盘**）。
fn run_early_action(action: EarlyAction) -> bool {
    match action {
        EarlyAction::Run => false,
        EarlyAction::ShowVersion => {
            println!("{VERSION_LINE}");
            true
        }
        EarlyAction::ShowHelp => {
            print!("{}", help_text());
            true
        }
    }
}

/// 8.3：命令行开关（优先级 **高于** 配置文件，见附 4）。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct Cli {
    /// `--secs N` / 裸 `N`（冒烟用）；无参数则常驻。
    secs: Option<u64>,
    /// `--no-suppress`：强制不屏蔽 PC 输入（交互式验收用）。
    no_suppress: bool,
    /// `--config <path>`：覆盖默认配置路径。
    config: Option<PathBuf>,
    /// `--log-level <level>`：覆盖 `app.log_level`（8.4 由 `logging::init` 消费）。
    log_level: Option<String>,
    /// 8.6 增加、8.4 消费：`--log-file <path>` 覆盖 `app.log_file`（写文件 + 轮转）。
    log_file: Option<String>,
}

fn parse_cli_from(args: &[String]) -> Cli {
    let secs = if let Some(p) = args.iter().position(|a| a == "--secs") {
        args.get(p + 1).and_then(|v| v.parse().ok())
    } else {
        args.first().and_then(|v| v.parse().ok())
    };
    let value_after = |flag: &str| -> Option<String> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|p| args.get(p + 1))
            .cloned()
    };
    Cli {
        secs,
        no_suppress: args.iter().any(|a| a == "--no-suppress"),
        config: value_after("--config").map(PathBuf::from),
        log_level: value_after("--log-level"),
        log_file: value_after("--log-file"),
    }
}

/// `%APPDATA%\ZKey\config.toml`；`APPDATA` 缺失时退到当前目录（路径拼装在纯逻辑层）。
fn default_config_path() -> PathBuf {
    let base = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    config::path_under(&base)
}

/// 8.11：GUI 子系统不自动创建控制台，但**显式重定向**的 stdout（终端里启动、
/// `> log 2>&1`）仍然有效。先尝试复用父进程控制台，再检查 stdout 句柄是否可写。
///
/// `AttachConsole(ATTACH_PARENT_PROCESS)` 只**复用、不新建**窗口：在 cmd /
/// PowerShell / Windows Terminal 里启动时会附加到父控制台（`--version` 与日志
/// 可见）；双击 Explorer 时父进程无控制台 → 调用失败，进程保持无控制台状态。
#[cfg(windows)]
fn ensure_output_channel() -> bool {
    use windows::Win32::System::Console::{
        AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
    };
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        GetStdHandle(STD_OUTPUT_HANDLE)
            .map(|h| !h.is_invalid())
            .unwrap_or(false)
    }
}

/// 非 Windows 目标没有控制台概念；保留 true 让纯逻辑单测跨平台通过。
#[cfg(not(windows))]
fn ensure_output_channel() -> bool {
    true
}

/// 无控制台时自动启用的日志路径：与 config.toml 同目录的 `zkey.log`。
fn default_log_file_path() -> PathBuf {
    default_config_path().with_file_name("zkey.log")
}

/// 8.11 兜底策略（纯函数，便于单测）：仅当「stdout 不可用且未指定日志文件」时
/// 自动启用文件日志，避免 GUI 双击启动后 `io::stdout()` 静默丢掉全部日志。
fn need_fallback_log_file(has_stdout: bool, configured: &str) -> bool {
    !has_stdout && configured.trim().is_empty()
}

/// 命令行 `--no-suppress` 优先级高于 `[input].suppress`。
fn effective_suppress(cfg_suppress: bool, cli_no_suppress: bool) -> bool {
    cfg_suppress && !cli_no_suppress
}

/// `[serial]` → 串口线程参数（纯函数，可单测）。
fn worker_config(cfg: &AppConfig) -> WorkerConfig {
    WorkerConfig {
        vid: cfg.serial.vid,
        baud: cfg.serial.baud,
        require_pid: cfg.serial.require_pid(),
        max_retries: cfg.serial.max_retries as usize,
        retry_delay_ms: cfg.serial.retry_delay_ms,
    }
}

/// `[input]` → 翻译器配置（纯函数，可单测）。`move_scale` 由钩子线程用原子量动态覆盖，
/// 这里仍填一份一致的初值，避免两处默认值漂移。
fn translator_config(cfg: &AppConfig) -> TranslatorConfig {
    TranslatorConfig {
        move_scale: cfg.input.move_scale_permille as f32 / 1000.0,
        wheel_divisor: cfg.input.wheel_divisor,
        forward_gui: cfg.input.forward_gui,
        forward_lock: cfg.input.forward_lock,
        enable_consumer: cfg.input.enable_consumer,
        ..TranslatorConfig::default()
    }
}

/// hotkey-config A7：正在配置的是「接管」还是「释放」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Capture,
    Release,
}

impl HotkeySlot {
    /// 中文标签，仅用于日志与弹窗标题。
    fn label(self) -> &'static str {
        match self {
            HotkeySlot::Capture => "接管",
            HotkeySlot::Release => "释放",
        }
    }
}

/// hotkey-config A7：是否应忽略一次「配置热键」菜单点击（纯函数，可单测）。
/// 弹窗已开或事务进行中时忽略，避免重复 Pause / 重复弹窗（重入保护）。
fn should_ignore_config_click(configuring: bool, dialog_open: bool) -> bool {
    configuring || dialog_open
}

/// hotkey-config A7：一次改键事务的纯逻辑决策（可单测，无 Windows 依赖）。
///
/// 把「采集到的候选 spec → 是否写入 / 是否冲突 / 是否无变化」抽象成纯函数，主循环只负责
/// 兑现副作用（Pause/探测/Apply/落盘/刷新 UI）。四种输入见本文件单测。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitDecision {
    /// 候选与另一项相同（D8）或与当前项相同 → 不写入，配置零变更。
    Noop,
    /// 候选与另一项冲突 → 拒绝保存（提示文案由调用方给出）。
    Conflict,
    /// 候选有效且与当前不同 → 应把 `slot` 更新为 `spec`。
    Commit(HotkeySlot, HotkeySpec),
}

/// hotkey-config A7 核心纯函数：判定一次改键的落盘决策。
///
/// - `current`：事务开始前的生效组合 `(capture, release)`；
/// - `slot` / `candidate`：本次改哪一项、采集到的新组合；
/// - 返回 [`CommitDecision`]：冲突（与另一项相同）、无变化（与当前相同）、或提交。
///
/// 判定顺序（对应清单 D8 / 红线 7）：
/// 1. 候选与**另一项**冲突 → `Conflict`（会让状态机在 Capture/Release 间抖动）；
/// 2. 候选与**当前项**相同 → `Noop`（`config.toml` mtime 不变）；
/// 3. 否则 → `Commit`。
fn decide_hotkey_commit(
    current: (HotkeySpec, HotkeySpec),
    slot: HotkeySlot,
    candidate: HotkeySpec,
) -> CommitDecision {
    let (cap, rel) = current;
    let (other, same) = match slot {
        HotkeySlot::Capture => (rel, cap),
        HotkeySlot::Release => (cap, rel),
    };
    if hotkey::conflicts_with_each_other(&candidate, &other) {
        CommitDecision::Conflict
    } else if candidate == same {
        CommitDecision::Noop
    } else {
        CommitDecision::Commit(slot, candidate)
    }
}

/// hotkey-config A7：把 `(capture, release)` 中指定槽位替换为 `spec`，返回新 pair（纯函数）。
fn pair_with_slot(
    current: (HotkeySpec, HotkeySpec),
    slot: HotkeySlot,
    spec: HotkeySpec,
) -> (HotkeySpec, HotkeySpec) {
    match slot {
        HotkeySlot::Capture => (spec, current.1),
        HotkeySlot::Release => (current.0, spec),
    }
}

/// hotkey-config A7：按 `pair` 更新 `AppConfig` 的 `[hotkeys]`（纯数据变更，可单测）。
///
/// 返回是否真的发生变化，便于调用方决定是否 `save_config`。
fn apply_pair_to_config(cfg: &mut AppConfig, pair: (HotkeySpec, HotkeySpec)) -> bool {
    let changed = cfg.hotkeys.capture != pair.0 || cfg.hotkeys.release != pair.1;
    cfg.hotkeys.capture = pair.0;
    cfg.hotkeys.release = pair.1;
    changed
}

/// hotkey-config A7：向热键线程发一条命令并把回执降级成 `bool`（主循环用）。
///
/// 热键句柄不存在（初始注册失败）时视为「无需回滚」返回 `true`——钩子仍是主入口，
/// 双保险缺失不阻断改键；命令失败只 WARN，不 panic（8.2 失败回退约定）。
#[cfg(windows)]
fn send_hotkey_command(
    handle: Option<&hooks::HotkeyHandle>,
    cmd: hooks::HotkeyCommand,
    what: &str,
) -> bool {
    match handle {
        Some(h) => match h.command(cmd) {
            hooks::HotkeyReply::Ok => true,
            hooks::HotkeyReply::Err(e) => {
                log_warn!("[HOTKEY] {what}失败（热键双保险可能失效）：{e}");
                false
            }
        },
        // 热键线程本就不存在（初始注册失败）：无状态需回滚，不阻断流程。
        None => true,
    }
}

/// `[hotkeys]` → `input-hook` 的共享热键配置（纯函数，可单测）。
///
/// 依赖红线：input-hook 不依赖 hotkey crate，故这里把 `HotkeySpec { mods, vk }` 拆成数字对
/// `ComboSpec::new(mods, vk)` 注入；两边 mods 位布局一致（A1 已锁死），无需转换。
fn hotkey_config_from_app(cfg: &AppConfig) -> input_hook::HotkeyConfig {
    let cap = input_hook::classify::ComboSpec::new(cfg.hotkeys.capture.mods, cfg.hotkeys.capture.vk);
    let rel = input_hook::classify::ComboSpec::new(cfg.hotkeys.release.mods, cfg.hotkeys.release.vk);
    input_hook::HotkeyConfig::new(cap, rel)
}

/// hotkey-config A7：把新的 `(capture, release)` 原子写入钩子共享句柄（即时生效，零锁）。
/// 主线程调用；钩子线程下次按键快照读即见新 spec，无需重启。
fn apply_pair_to_hook(hook: &input_hook::HotkeyConfig, pair: (HotkeySpec, HotkeySpec)) {
    hook.set_capture(input_hook::classify::ComboSpec::new(pair.0.mods, pair.0.vk));
    hook.set_release(input_hook::classify::ComboSpec::new(pair.1.mods, pair.1.vk));
}

/// 配置写回失败只 WARN：内存中的配置照常生效，绝不因此中断运行（8.2 失败回退约定）。
fn save_config(path: &Path, cfg: &AppConfig) {
    if let Err(e) = config::save(path, cfg) {
        log_warn!("[CFG] 配置写回失败（{e}）；内存中的配置仍生效");
    }
}

/// 紧凑打印上行链路事件（避免每帧打印整个 `FrameBatch` 巨行，便于人工实时观察）。
fn short_link(e: &LinkEvent) -> String {
    match e {
        LinkEvent::BleLink { connected, encrypted } => {
            format!("BleLink c={connected} e={encrypted}")
        }
        LinkEvent::Nack { err, orig_cmd } => format!("Nack err={err:#x} cmd={orig_cmd:#x}"),
        LinkEvent::Unexpected { cmd } => format!("Unexpected cmd={cmd:#x}"),
    }
}

/// 8.4：链路事件的分级。
/// - NACK / 未知帧 / 「已连接但未加密」必须 **WARN**（8.1 加密降级曾卡 270 个 PONG 周期才被发现）；
/// - **BLE 状态发生变化**的那一帧提到 **INFO**：8.8 前置环境表 / README §2.3 都要在默认
///   日志里看到 `Link(BleLink c=true e=true)`，全降 DEBUG 会让判据消失；
/// - 其余重复 PONG（固件未连时约每 0.83s 一条）保持 DEBUG，默认不刷屏。
fn link_level(e: &LinkEvent, ble_changed: bool) -> Level {
    match e {
        LinkEvent::Nack { .. } | LinkEvent::Unexpected { .. } => Level::Warn,
        LinkEvent::BleLink {
            connected: true,
            encrypted: false,
        } => Level::Warn,
        LinkEvent::BleLink { .. } if ble_changed => Level::Info,
        LinkEvent::BleLink { .. } => Level::Debug,
    }
}

/// 纯逻辑：`last_ble` 记录上一次上报的 `(connected, encrypted)`，只在**变化**时返回 true。
fn is_ble_change(ev: &LinkEvent, last_ble: &mut Option<(bool, bool)>) -> bool {
    match ev {
        LinkEvent::BleLink {
            connected,
            encrypted,
        } => {
            let cur = (*connected, *encrypted);
            let c = *last_ble != Some(cur);
            *last_ble = Some(cur);
            c
        }
        _ => false,
    }
}

fn emit_link(ev: &LinkEvent, last_ble: &mut Option<(bool, bool)>) {
    let changed = is_ble_change(ev, last_ble);
    logging::emit(link_level(ev, changed), &format!("Link({})", short_link(ev)));
}

/// 进程 CPU 时间（kernel+user，单位 100ns），用于长稳自检的 CPU 占用率估算。
#[cfg(windows)]
fn process_cpu_time() -> u64 {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    unsafe {
        let mut creation = Default::default();
        let mut exit = Default::default();
        let mut kernel = Default::default();
        let mut user = Default::default();
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
        .is_ok()
        {
            filetime_to_u64(kernel) + filetime_to_u64(user)
        } else {
            0
        }
    }
}

#[cfg(windows)]
fn filetime_to_u64(ft: windows::Win32::Foundation::FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

/// 进程内存工作集（字节），用于长稳自检（RSS 曲线，无需任务管理器）。
#[cfg(windows)]
fn process_working_set() -> Option<u64> {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb).is_ok() {
            Some(pmc.WorkingSetSize as u64)
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
fn process_cpu_time() -> u64 {
    0
}
#[cfg(not(windows))]
fn process_working_set() -> Option<u64> {
    None
}

/// 每 60s 打印一行长稳自检（uptime / 帧 / 丢失 / 内存工作集 / CPU 占用）。
/// 8.4：格式由 `logging::format_stat` 纯函数锁死（单测覆盖字段），走 `emit_raw(Info, ...)`
/// **保持原文不带 `[LVL]` 前缀** —— 8.1 / 8.8 的 `grep -E '^\[STAT'` 脚本依赖这一点。
fn print_stats(
    now_ms: u64,
    frames: u64,
    lost: u64,
    dropped: u64,
    dropped_events: u64,
    rss: Option<u64>,
    cpu_pct: f64,
) {
    logging::emit_raw(
        Level::Info,
        &logging::format_stat(now_ms, frames, lost, dropped, dropped_events, rss, cpu_pct),
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 8.11：必须先于**任何** stdout 访问（含 --version / --help 的 println!）。
    let has_stdout = ensure_output_channel();
    let args: Vec<String> = env::args().skip(1).collect();
    // 8.6：`--version` / `--help` 必须早于任何副作用（配置读写、COM3、托盘、钩子）。
    if run_early_action(classify_early_args(&args)) {
        return Ok(());
    }
    let cli = parse_cli_from(&args);
    let secs = cli.secs;
    let cfg_path = cli.config.clone().unwrap_or_else(default_config_path);

    // ---- 8.3：启动时加载配置（坏文件 → 默认 + WARN，绝不中断启动）----
    // 8.4：logger 必须先于**任何**运行日志初始化；init 之前的消息先攒进 early_warnings，
    // init 之后统一输出，避免出现「无级别裸 println」与行交错。
    let loaded = config::load_or_default(&cfg_path);
    let mut app_cfg = loaded.config;
    let mut early_warnings: Vec<String> = loaded.warnings.clone();
    if let Some(level) = &cli.log_level {
        app_cfg.app.log_level = level.clone();
        // validate 会把非法值钳回 "info"，并返回 WARN（与 8.3 行为一致）。
        early_warnings.extend(app_cfg.validate());
    }
    if let Some(path) = &cli.log_file {
        app_cfg.app.log_file = path.clone();
    }
    // 8.11：GUI 双击启动既无控制台也无重定向 stdout。此时若未指定日志文件，
    // 自动落到 %APPDATA%\ZKey\zkey.log（10 MiB×3 轮转），
    // 否则 logging::write_inner 的 io::stdout().write_all 会静默丢弃全部日志。
    if need_fallback_log_file(has_stdout, &app_cfg.app.log_file) {
        app_cfg.app.log_file = default_log_file_path().to_string_lossy().into_owned();
        early_warnings.push(format!(
            "无控制台输出（GUI 双击启动）：日志自动写入 {}",
            app_cfg.app.log_file
        ));
    }
    let console_level = logging::parse_level(&app_cfg.app.log_level);
    if let Err(w) = logging::init(console_level, &app_cfg.app.log_file) {
        early_warnings.push(w);
    }
    // 钩子线程的诊断输出全部经同一个 logger（输出锁）；必须在 install() 之前注入。
    input_hook::set_diagnostic_sink(Some(logging::diag_sink), logging::max_level_u8());

    log_info!("[CFG] 配置文件 = {}", cfg_path.display());
    if loaded.created {
        log_info!("[CFG] 首次运行：已写入默认配置模板");
    }
    if let Some(level) = &cli.log_level {
        log_info!("[CFG] --log-level 覆盖 app.log_level = {:?} → {}", level, console_level.as_str());
    }
    if let Some(path) = &cli.log_file {
        log_info!("[CFG] --log-file 覆盖 app.log_file = {path:?}（文件全量记录至 trace）");
    }
    for w in &early_warnings {
        log_warn!("[CFG] {w}");
    }
    log_info!(
        "[LOG] console={} file={}",
        console_level.as_str(),
        if app_cfg.app.log_file.trim().is_empty() {
            "off"
        } else {
            "on (<=10MiB x3)"
        }
    );
    log_trace!("[LOG] trace 级输出已启用");
    let suppress = effective_suppress(app_cfg.input.suppress, cli.no_suppress);
    let worker_cfg = worker_config(&app_cfg);
    let tcfg = translator_config(&app_cfg);
    let exe_path = env::current_exe().unwrap_or_else(|_| PathBuf::from("zkey.exe"));
    log_info!(
        "[CFG] vid=0x{:04X} pid=0x{:04X} baud={} hb={}/{}ms retries={} speed={} suppress={}（config={}，--no-suppress={}）",
        app_cfg.serial.vid,
        app_cfg.serial.pid,
        app_cfg.serial.baud,
        app_cfg.serial.heartbeat_interval_ms,
        app_cfg.serial.heartbeat_timeout_ms,
        app_cfg.serial.max_retries,
        app_cfg.input.move_scale_permille,
        suppress,
        app_cfg.input.suppress,
        cli.no_suppress
    );
    log_info!(
        "{VERSION_LINE}：单一消息循环{}；捕获态屏蔽 PC = {suppress}",
        match secs {
            Some(s) => format!("，{s}s 后自动退出（冒烟）"),
            None => "，托盘「退出」结束".to_string(),
        }
    );

    // 声明顺序 = Drop 逆序：tray 先建 → 最后 drop；worker 后建 → 最先 drop（join 完再收托盘）。
    let mut tray = Tray::new()?;
    log_info!("托盘已创建（右下角，或「隐藏的图标」三角里）");

    // 8.3：开机自启以 HKCU Run 为事实来源，同步菜单勾选与配置值。
    let mut autostart_on = match autostart::is_enabled() {
        Ok(v) => v,
        Err(e) => {
            log_warn!("[CFG] 读取开机自启状态失败（{e}）；沿用配置值 {}", app_cfg.app.autostart);
            app_cfg.app.autostart
        }
    };
    tray.set_autostart(autostart_on);
    tray.set_move_scale(app_cfg.input.move_scale_permille);
    if app_cfg.app.autostart != autostart_on {
        log_info!(
            "[CFG] 开机自启以注册表实际值为准：config={} → registry={autostart_on}",
            app_cfg.app.autostart
        );
        app_cfg.app.autostart = autostart_on;
        save_config(&cfg_path, &app_cfg);
    }

    let capturing = Arc::new(AtomicBool::new(false));
    // 8.2：AppEvent 通道溢出丢弃计数（PC 侧），与 `io.dropped()` 的协议解析丢弃严格区分。
    let drops = DropCounter::new();
    let (tx, rx) = mpsc::sync_channel::<AppEvent>(256);
    let (worker0, rx_port) = serial_worker::spawn_serial_worker(worker_cfg, tx.clone())?;
    let mut worker = Some(worker0); // 退出时 `take()` 即 stop + join

    // ---- 7.7：装 LL 钩子 + 全局热键（都投 AppEvent 到主循环） ----
    // 捕获态写入门控：suppress=true 时捕获态非释放组合屏蔽 PC 自身输入（产品行为）。
    // 先 false 可验「转发正确性」、再 true 验「屏蔽」（docs/phase7.md §7.7 风险项）。
    // 阶段 8：鼠标速度（千分之一，1000 = 1.0x）共享句柄 —— 托盘菜单写、钩子线程读。
    // 8.3：初值来自 config.toml（加载后已由 pc-remote 用同一值初始化托盘勾选与原子量，
    // 三处常量相等由本文件末尾的单测锁死）。
    let move_scale = Arc::new(AtomicU32::new(app_cfg.input.move_scale_permille));
    // hotkey-config A3：把 config 的 HotkeySpec 转成 input-hook 的纯数字 ComboSpec（红线：
    // input-hook 不依赖 hotkey crate），共享句柄交钩子线程快照读；paused 供 A5 弹窗置位。
    let hook_hotkeys = Arc::new(hotkey_config_from_app(&app_cfg));
    let paused = Arc::new(AtomicBool::new(false));
    let hotkey_specs = (app_cfg.hotkeys.capture, app_cfg.hotkeys.release);
    // A3：托盘 tooltip 立即显示配置中的热键（不再说旧文案）。
    tray.set_hotkey_labels(
        &app_cfg.hotkeys.capture.to_string(),
        &app_cfg.hotkeys.release.to_string(),
    );
    let hook_sink = Box::new(hooks::HookBridge::new(
        Arc::clone(&capturing),
        tx.clone(),
        drops.clone(),
    ));
    // 8.2 安装失败策略（明确报错 + 退出，绝不静默半死）：LL 钩子是输入接管的唯一主入口，
    // 装不上就没有继续常驻的意义；错误信息里把这一点说清楚。
    let hook_guard = input_hook::install(
        input_hook::HookOptions {
            suppress,
            move_scale: Arc::clone(&move_scale),
            // 8.3：wheel_divisor / forward_gui / forward_lock / enable_consumer 注入钩子线程。
            translator: tcfg,
            hotkeys: Arc::clone(&hook_hotkeys),
            paused: Arc::clone(&paused),
        },
        hook_sink,
    )
    .map_err(|e| {
        log_error!("[HOOK] 安装输入钩子失败：{e:?}；程序明确退出，不进入静默半死状态");
        format!("安装输入钩子失败：{e:?}；程序明确退出，不进入静默半死状态")
    })?;
    log_info!(
        "钩子已安装（键盘+鼠标 LL 钩子；{} 接管 / {} 释放）",
        app_cfg.hotkeys.capture,
        app_cfg.hotkeys.release
    );
    // 8.2 降级策略（明确 ERROR + 可诊断地继续）：Raw Input 注册失败只影响鼠标位移，
    // 键盘转发仍可用，但必须显式告警，不能像旧版那样只 eprintln 一行就当没事。
    if hook_guard.raw_input_ready() {
        log_info!("Raw Input 已注册（鼠标位移走 WM_INPUT 设备相对量）");
    } else {
        log_error!("[HOOK] Raw Input 未注册：鼠标位移不可用，键盘转发仍正常；请确认运行在交互式桌面会话");
    }
    let mut hook_guard = Some(hook_guard); // 退出时 `take()` 即 Drop → 卸载钩子

    // 热键双保险（钩子已是主入口；按 config 的 spec 注册，失败不致命，继续跑）。
    let mut hotkey = hooks::HotkeyHandle::spawn(tx.clone(), drops.clone(), hotkey_specs).ok();
    if hotkey.is_some() {
        log_info!(
            "热键已注册（{} / {} 双保险）",
            app_cfg.hotkeys.capture,
            app_cfg.hotkeys.release
        );
    } else {
        log_warn!("[HOTKEY] 热键未注册（仅钩子仍可用；主入口不受影响）");
    }

    // 8.3：心跳周期 / 翻译器配置来自 config.toml（`validate` 已保证 timeout > interval）。
    let mut rt = Runtime::with_config(
        tcfg,
        Heartbeat::new(
            app_cfg.serial.heartbeat_interval_ms,
            app_cfg.serial.heartbeat_timeout_ms,
        ),
    );
    let mut host = RealHost {
        io: SerialIo::new(),
        tray: &mut tray,
        capturing: Arc::clone(&capturing),
        move_scale: Arc::clone(&move_scale),
        frames: 0,
        lost_writes: 0,
        link_lost: false,
    };

    let start = Instant::now();
    let now_ms = || u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    // 长稳自检：每 60s 打印一行摘要（内存工作集 / CPU 占用），无需任务管理器。
    let mut last_stats = Instant::now();
    let mut last_cpu_time = process_cpu_time();
    // 8.4：8.1 实测 BLE 握手期可连续数百个 PONG 周期触发误报 HeartbeatTimeout，
    // WARN 必须节流（60s 一条 + 累计次数），否则日志分级反而制造新洪流。
    let mut hb_ignored: u64 = 0;
    let mut last_hb_warn = Instant::now();
    // BLE 状态去重：只在 (connected, encrypted) 变化时把 Link 行提到 INFO。
    let mut last_ble: Option<(bool, bool)> = None;
    // hotkey-config A5：采键弹窗句柄（独立线程）。`configuring` 防重入，任一路径都要
    // 复位 paused，否则钩子会一直透传、用户以为「键盘失灵」。
    let mut dialog: Option<hotkey_dialog::DialogHandle> = None;
    let mut configuring = false;
    // hotkey-config A7：本次事务改的是哪一项（弹窗结果回来后据此落盘）+ 事务开始前的
    // 生效组合（失败/冲突时精确回滚——不用 A6 的 Resume「回到 spawn initial」，避免
    // 连续改两次键时回滚错乱）。
    let mut pending_slot: Option<HotkeySlot> = None;
    let mut active_specs = hotkey_specs;

    'run: while !timeout_reached(&start, secs) {
        let now = now_ms();
        // 每 60s 打印长稳自检（在高频 Link/Frames 洪流之外给出可回溯的摘要行）
        if last_stats.elapsed() >= Duration::from_secs(60) {
            let cpu_now = process_cpu_time();
            let wall_ms = last_stats.elapsed().as_millis() as f64;
            let cpu_ms = cpu_now.saturating_sub(last_cpu_time) as f64 / 10_000.0; // 100ns→ms
            let cpu_pct = if wall_ms > 0.0 { cpu_ms / wall_ms * 100.0 } else { 0.0 };
            let rss = process_working_set();
            print_stats(
                now,
                host.frames,
                host.lost_writes,
                host.io.dropped(),
                drops.load(),
                rss,
                cpu_pct,
            );
            last_stats = Instant::now();
            last_cpu_time = cpu_now;
        }
        let mut events: Vec<AppEvent> = Vec::new();
        let mut lost = false;

        // ① 非阻塞 Win32 泵 + 托盘菜单/双击
        host.pump_tray();
        for a in host.poll_tray() {
            match a {
                // 阶段 8：鼠标速度是**纯运行时配置**，与捕获状态无关 → 不进状态机，
                // 直接写共享原子量（钩子线程下次处理位移即生效）+ 刷新菜单勾选。
                // 8.3：同时原子写回 config.toml，重启后仍勾在上次档位（11-02 遗留项收口）。
                TrayAction::SetMoveScale(p) => {
                    host.set_move_scale(p);
                    app_cfg.input.move_scale_permille = p;
                    save_config(&cfg_path, &app_cfg);
                    log_info!("[CFG] 鼠标速度 = {:.2}x（已写回配置）", f64::from(p) / 1000.0);
                    continue;
                }
                // 8.3：开机自启。注册表写入成功才改配置与勾选，失败则三者都保持原状。
                TrayAction::ToggleAutostart => {
                    let next = !autostart_on;
                    match autostart::set_enabled(next, &exe_path) {
                        Ok(()) => {
                            autostart_on = next;
                            app_cfg.app.autostart = next;
                            host.tray.set_autostart(next);
                            save_config(&cfg_path, &app_cfg);
                            log_info!("[CFG] 开机自启 = {next}（HKCU Run，已写回配置）");
                        }
                        Err(e) => log_warn!(
                            "[CFG] 开机自启设置失败（{e}）；配置与菜单保持 {autostart_on}"
                        ),
                    }
                    continue;
                }
                // hotkey-config A4/A5/A7：热键设置子菜单两项 → 打开独立线程采键弹窗。
                // 打开期间 paused=true（D5：钩子完全透传，采的键不会被自己吞掉/转发手机）。
                // A7 D7：先发 Pause 注销本程序两个热键，避免 probe 时把「自己的另一热键」
                // 误判为占用；结果回来后按冲突/取消分别 Resume 或 Apply。**不投状态机**。
                TrayAction::ConfigureCaptureHotkey | TrayAction::ConfigureReleaseHotkey => {
                    if should_ignore_config_click(configuring, dialog.is_some()) {
                        continue; // 重入保护：弹窗已开时忽略再次点击
                    }
                    let slot = if a == TrayAction::ConfigureCaptureHotkey {
                        HotkeySlot::Capture
                    } else {
                        HotkeySlot::Release
                    };
                    // Pause 先于弹窗：等回执确保 OS 层已无本程序热键，探测才准确。
                    send_hotkey_command(
                        hotkey.as_ref(),
                        hooks::HotkeyCommand::Pause,
                        "热键暂停",
                    );
                    configuring = true;
                    pending_slot = Some(slot);
                    paused.store(true, Ordering::Relaxed);
                    log_info!("[HOTKEY] 开始配置{}设备热键（采键弹窗已打开）", slot.label());
                    match hotkey_dialog::spawn(&format!("设置{}设备热键", slot.label())) {
                        Ok(handle) => dialog = Some(handle),
                        Err(e) => {
                            // 初始化失败必须复位，否则钩子永久透传；并 Resume 恢复 OS 热键。
                            log_error!("[HOTKEY] 采键弹窗启动失败：{e}");
                            send_hotkey_command(
                                hotkey.as_ref(),
                                hooks::HotkeyCommand::Apply(active_specs),
                                "热键恢复",
                            );
                            paused.store(false, Ordering::Relaxed);
                            configuring = false;
                            pending_slot = None;
                        }
                    }
                    continue;
                }
                _ => events.push(AppEvent::Tray(a)),
            }
        }

        // ①b hotkey-config A5/A7：poll 采键弹窗结果（独立线程，主循环不阻塞）。
        // 无论 Ready / 取消 / 冲突，都要复位 paused 与 configuring 并恢复 OS 热键，
        // 否则钩子永久透传、旧热键丢失、无法再次改键（红线 6「paused 覆盖所有路径」）。
        if let Some(handle) = dialog.as_ref() {
            if let Some(result) = handle.try_result() {
                let _ = dialog.take();
                paused.store(false, Ordering::Relaxed);
                configuring = false;
                let slot = pending_slot.take();
                match result {
                    Err(()) => {
                        log_info!("[HOTKEY] 取消配置，热键不变");
                        send_hotkey_command(
                            hotkey.as_ref(),
                            hooks::HotkeyCommand::Apply(active_specs),
                            "取消后热键恢复",
                        );
                    }
                    Ok(candidate) => {
                        match slot {
                            None => {
                                // 防御：结果回来却没有待配置槽位（不应发生），只回滚。
                                log_warn!("[HOTKEY] 采到 {candidate} 但无待配置槽位，放弃写入");
                                send_hotkey_command(
                                    hotkey.as_ref(),
                                    hooks::HotkeyCommand::Apply(active_specs),
                                    "异常后热键恢复",
                                );
                            }
                            Some(slot) => {
                                // A7 纯逻辑判定：冲突（与另一项相同）/ 无变化 / 提交。
                                match decide_hotkey_commit(active_specs, slot, candidate) {
                                    CommitDecision::Conflict => {
                                        log_warn!(
                                            "[HOTKEY] 组合 {candidate} 与另一热键相同，不予保存"
                                        );
                                        send_hotkey_command(
                                            hotkey.as_ref(),
                                            hooks::HotkeyCommand::Apply(active_specs),
                                            "冲突后热键恢复",
                                        );
                                    }
                                    CommitDecision::Noop => {
                                        log_info!("[HOTKEY] 组合未变化，配置不变");
                                        send_hotkey_command(
                                            hotkey.as_ref(),
                                            hooks::HotkeyCommand::Apply(active_specs),
                                            "无变化后热键恢复",
                                        );
                                    }
                                    CommitDecision::Commit(slot, spec) => {
                                        // D6：对候选组合做 OS 级占用探测（此时已 Pause，
                                        // 不会把本程序的另一热键误判为占用）。
                                        match hotkey::probe(&spec) {
                                            Err(conflict) => {
                                                log_warn!(
                                                    "[HOTKEY] 组合 {spec} 探测失败：{conflict}，不予保存"
                                                );
                                                send_hotkey_command(
                                                    hotkey.as_ref(),
                                                    hooks::HotkeyCommand::Apply(active_specs),
                                                    "占用后热键恢复",
                                                );
                                            }
                                            Ok(()) => {
                                                // 探测通过：先 Apply 到 OS 层，成功后才落盘。
                                                let new_pair = pair_with_slot(active_specs, slot, spec);
                                                let applied = send_hotkey_command(
                                                    hotkey.as_ref(),
                                                    hooks::HotkeyCommand::Apply(new_pair),
                                                    "新热键注册",
                                                );
                                                if applied {
                                                    // 三处同步更新：配置落盘 / 钩子原子量 / 托盘文案。
                                                    if apply_pair_to_config(&mut app_cfg, new_pair) {
                                                        save_config(&cfg_path, &app_cfg);
                                                    }
                                                    apply_pair_to_hook(&hook_hotkeys, new_pair);
                                                    host.tray.set_hotkey_labels(
                                                        &new_pair.0.to_string(),
                                                        &new_pair.1.to_string(),
                                                    );
                                                    active_specs = new_pair;
                                                    log_info!(
                                                        "[HOTKEY] 已将{}热键改为 {spec}（即时生效，已写回配置）",
                                                        slot.label()
                                                    );
                                                } else {
                                                    // Apply 失败：回滚到事务前的生效组合，配置零写入。
                                                    send_hotkey_command(
                                                        hotkey.as_ref(),
                                                        hooks::HotkeyCommand::Apply(active_specs),
                                                        "注册失败后热键恢复",
                                                    );
                                                    log_warn!("[HOTKEY] 新热键注册失败，已回滚，配置不变");
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // ② 串口线程移交过来的句柄（长持，绝不反复开关）
        match rx_port.try_recv() {
            Ok(h) => {
                log_info!("opened {} (baud {})", h.name, worker_cfg.baud);
                host.io.install(h);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break 'run, // 串口线程没了
        }

        // ③ 汇聚后台事件（7.7 起：钩子帧 / 热键）
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        // ④ 串口读（非阻塞：先 bytes_to_read>0 才 read）
        match host.io.poll_rx() {
            RxStatus::Idle => {}
            RxStatus::Events(evs) => {
                // 8.4：不再在这里重复打一行 `  rx ...`；统一在下面的事件循环里由
                // `emit_link` 按级别输出一次（既降行数，也避免同一事件两行）。
                for e in evs {
                    events.push(AppEvent::Link(e));
                }
            }
            RxStatus::Lost => {
                log_error!("[SERIAL] rx LOST（串口真丢失，进入重连流程）");
                lost = true;
            }
        }

        // ⑤ 心跳：到周期发 PING；超时投 HeartbeatTimeout
        if !serial_worker::maybe_ping(&rt, &mut host.io, now) && host.io.has_port() {
            log_error!("[SERIAL] ping LOST（串口真丢失，进入重连流程）");
            lost = true;
        }
        serial_worker::collect_heartbeat(&mut rt, now, &mut events);

        // ⑥ 交给编排内核（唯一状态持有者 + 唯一写者）
        let mut quit = false;
        for ev in events {
            // ⚠️ 关键修复（阶段 7 致命 BUG，8.1 抽成可测纯函数防回退）：
            // 句柄存活时忽略 HeartbeatTimeout，避免 BLE 握手期误报腰斩捕获。
            // 详见 runtime::should_ignore_heartbeat_timeout 的文档。
            if should_ignore_heartbeat_timeout(ev, host.io.has_port()) {
                hb_ignored += 1;
                if last_hb_warn.elapsed() >= Duration::from_secs(60) {
                    log_warn!(
                        "[HB] 忽略 HeartbeatTimeout ×{hb_ignored}（串口句柄仍存活，8.1 防误报）"
                    );
                    hb_ignored = 0;
                    last_hb_warn = Instant::now();
                }
                continue;
            }
            // 8.4 分级：高频帧/链路 → DEBUG；NACK/加密降级 → WARN（link_level）；
            // 其余（K/Q、USB、Tray、心跳超时等状态迁移）→ **INFO**，保证 8.1 A/E 判据可见。
            match &ev {
                AppEvent::Frames(b) => log_debug!("Frames({})", b.len),
                AppEvent::Link(e) => emit_link(e, &mut last_ble),
                other => log_info!("[EVENT] {other:?}"),
            }
            if rt.handle(ev, &mut host, now) == Outcome::Quit {
                quit = true;
            }
        }
        if host.link_lost {
            host.link_lost = false;
            lost = true;
        }

        // 断线：主线程只「关句柄 + 通知」；UsbDisconnected 由串口线程统一发出（7.5 约定）
        if lost && host.io.has_port() {
            host.io.drop_port();
            if let Some(w) = worker.as_ref() {
                w.notify_lost();
            }
        }

        if quit {
            break 'run;
        }
        thread::sleep(Duration::from_millis(POLL_MS));
    }

    // hotkey-config A5/A7：退出时若采键弹窗还开着，等它收尾（避免遗留孤儿窗口/线程），
    // 并复位 paused（它是钩子线程仍会读的原子量）。configuring / pending_slot 是主线程
    // 局部变量，进程退出即销毁，无需复位。此时热键已被 Pause 注销；随后 hotkey.take()
    // 触发线程退出 + WinRegistrar Drop，OS 热键自然清空，无需 Apply(active_specs)。
    if let Some(handle) = dialog.take() {
        paused.store(false, Ordering::Relaxed);
        match handle.wait() {
            Some(Ok(spec)) => log_info!("[HOTKEY] 退出时采到 {spec}（未落盘）"),
            Some(Err(())) => log_info!("[HOTKEY] 退出时弹窗取消"),
            None => log_warn!("[HOTKEY] 退出时弹窗未回传结果"),
        }
    }

    // ---- 优雅退出：按 shutdown_plan 的顺序卸载 ----
    // INFO：8.1 E 场景 / 8.8 #5 的退出摘要判据，默认级别必须可读。
    log_info!(
        "退出中：state={:?} frames={} lost_writes={} dropped={} dropped_events={}",
        rt.state(),
        host.frames,
        host.lost_writes,
        host.io.dropped(),
        drops.load()
    );
    for step in shutdown_plan(rt.is_capturing()) {
        match step {
            // 仍在捕获 → 先兑现一次 Release（含 RELEASE_ALL + 清槽）
            ShutdownStep::ReleaseCapture => {
                let _ = rt.handle(AppEvent::Quit, &mut host, now_ms());
            }
            // 卸载 LL 钩子：drop HookGuard → 向钩子线程投 WM_QUIT + join。
            ShutdownStep::UninstallHooks => {
                hook_guard.take();
            }
            // 注销全局热键：drop HotkeyHandle → 投 WM_QUIT + join → UnregisterHotKey。
            ShutdownStep::UnregisterHotkeys => {
                hotkey.take();
            }
            ShutdownStep::StopHeartbeat => host.heartbeat(false),
            ShutdownStep::CloseSerial => host.io.drop_port(),
            ShutdownStep::HideTray => host.tray.set_state(TrayState::Disconnected),
            // 取出即 Drop：内部 stop + join 串口线程
            ShutdownStep::JoinSerialWorker => {
                worker.take();
            }
        }
    }
    log_info!("已退出");
    Ok(())
}

fn timeout_reached(start: &Instant, secs: Option<u64>) -> bool {
    match secs {
        Some(s) => start.elapsed() >= Duration::from_secs(s),
        None => false,
    }
}

// ===================== 7.7 接线回归（无需硬件，锁定「钩子信号 → 主循环 → 迁移 → 转发」） =====================
//
// 端到端 K/Q + 手机同步必须人工物理按键验收（docs/phase7.md §7.7），但「钩子/热键投出的
// `AppEvent` 经 `Runtime` 兑现」这条最易错的胶水路径可以在无硬件下用真实 channel 锁死。
#[cfg(test)]
mod tests {
    use super::*;
    use hid_translator::FrameBatch;
    use input_hook::HookSink;
    use pc_remote::runtime::{Host, Runtime};
    use serial_protocol::{key_down_plain, Encoded};
    use state_machine::{Event, State, TrayState};

    /// 最小宿主：只记录动作序列。
    #[derive(Default)]
    struct FakeHost {
        frames: Vec<Vec<u8>>,
        hooks: Vec<bool>,
        tray: Vec<TrayState>,
    }

    impl Host for FakeHost {
        fn write_frame(&mut self, f: &Encoded) {
            self.frames.push(f.as_slice().to_vec());
        }
        fn set_hooks(&mut self, on: bool) {
            self.hooks.push(on);
        }
        fn update_tray(&mut self, s: TrayState) {
            self.tray.push(s);
        }
        fn heartbeat(&mut self, _on: bool) {}
    }

    /// 把 HookBridge 投出的 `AppEvent` 从 channel 取出并喂给 `Runtime`。
    fn drain(rt: &mut Runtime, host: &mut FakeHost, rx: &mpsc::Receiver<AppEvent>, now: u64) {
        while let Ok(ev) = rx.try_recv() {
            let _ = rt.handle(ev, host, now);
        }
    }

    #[test]
    fn signal_capture_transitions_to_capturing() {
        let capturing = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<AppEvent>(16);
        let mut bridge = hooks::HookBridge::new(Arc::clone(&capturing), tx, DropCounter::new());

        // 钩子识别到配置的接管组合 → 投 Hotkey(Capture)
        bridge.signal(Event::Capture);
        let ev = rx.try_recv().unwrap();
        assert!(matches!(ev, AppEvent::Hotkey(Event::Capture)));

        let mut rt = Runtime::new();
        let mut host = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut host, 1_000);
        let _ = rt.handle(ev, &mut host, 1_000);

        assert!(rt.is_capturing(), "K 信号必须进入 Capturing");
        assert_eq!(host.hooks, vec![true], "Capture 必须 EnableHooks（钩子开始屏蔽/转发）");
        assert_eq!(host.tray, vec![TrayState::ConnectedIdle, TrayState::Capturing]);
    }

    #[test]
    fn signal_release_returns_to_released() {
        let capturing = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<AppEvent>(16);
        let mut bridge = hooks::HookBridge::new(Arc::clone(&capturing), tx, DropCounter::new());

        let mut rt = Runtime::new();
        let mut host = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut host, 1_000);
        bridge.signal(Event::Capture);
        drain(&mut rt, &mut host, &rx, 1_000);
        assert!(rt.is_capturing());

        // 钩子识别到 Q → 投 Hotkey(Release)
        bridge.signal(Event::Release);
        drain(&mut rt, &mut host, &rx, 1_000);
        assert_eq!(rt.state(), State::Released, "Q 信号必须回到 Released");
        assert!(host.hooks.contains(&false), "Release 必须 DisableHooks");
    }

    #[test]
    fn emit_frames_forwarded_only_when_capturing() {
        let capturing = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<AppEvent>(16);
        let mut bridge = hooks::HookBridge::new(Arc::clone(&capturing), tx, DropCounter::new());

        // 钩子翻译出一帧 'a' down
        let mut batch = FrameBatch::new();
        batch.push(key_down_plain(0x04)).unwrap();
        bridge.emit_frames(&batch);
        let ev = rx.try_recv().unwrap();
        assert!(matches!(ev, AppEvent::Frames(_)));

        // 未捕获：整批丢弃
        let mut rt = Runtime::new();
        let mut host = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut host, 1_000);
        let _ = rt.handle(ev, &mut host, 1_000);
        assert!(host.frames.is_empty(), "非捕获态不得转发帧：{:?}", host.frames);

        // 捕获后再投同一帧：应写出
        bridge.signal(Event::Capture);
        drain(&mut rt, &mut host, &rx, 1_000);
        assert!(rt.is_capturing());
        bridge.emit_frames(&batch);
        let ev2 = rx.try_recv().unwrap();
        let _ = rt.handle(ev2, &mut host, 1_000);
        assert_eq!(host.frames.len(), 1, "捕获态必须转发帧");
    }

    // ===================== 8.3 配置接线回归（7 例，纯逻辑无需硬件） =====================

    /// 单一事实来源：配置层的 5 档必须与托盘菜单档位逐项相等（防改档位时漂移）。
    #[test]
    fn speed_presets_match_config_steps() {
        let menu: Vec<u32> = tray::SPEED_PRESETS.iter().map(|(p, _)| *p).collect();
        assert_eq!(menu.as_slice(), &config::SPEED_STEPS);
    }

    /// 三处默认速度常量必须相等：config / tray / input-hook（8.3 红线）。
    #[test]
    fn default_speed_constants_agree() {
        let c = AppConfig::default().input.move_scale_permille;
        assert_eq!(c, tray::DEFAULT_SPEED_PERMILLE);
        assert_eq!(c, input_hook::DEFAULT_MOVE_SCALE_PERMILLE);
        assert_eq!(c, config::SPEED_STEPS[2]);
    }

    /// hotkey-config A3 单一事实来源：config 默认 = hotkey spec = input-hook 数字对 = tray 文案。
    #[test]
    fn default_hotkeys_agree_across_four_crates() {
        use hotkey::spec as hk;
        let c = AppConfig::default();
        // config ← hotkey spec
        assert_eq!(c.hotkeys.capture, hk::DEFAULT_CAPTURE);
        assert_eq!(c.hotkeys.release, hk::DEFAULT_RELEASE);
        // hotkey spec → input-hook 数字对（经 helper）
        let shared = hotkey_config_from_app(&c);
        assert_eq!(shared.capture().mods, hk::DEFAULT_CAPTURE.mods);
        assert_eq!(shared.capture().vk, hk::DEFAULT_CAPTURE.vk);
        assert_eq!(shared.release().mods, hk::DEFAULT_RELEASE.mods);
        assert_eq!(shared.release().vk, hk::DEFAULT_RELEASE.vk);
        // tray 默认文案 ← hotkey spec Display
        assert_eq!(tray::DEFAULT_CAPTURE_LABEL, hk::DEFAULT_CAPTURE.to_string());
        assert_eq!(tray::DEFAULT_RELEASE_LABEL, hk::DEFAULT_RELEASE.to_string());
        // help 文案与 tooltip 文案一致（默认态）。
        assert!(HELP_BODY.contains(hk::DEFAULT_CAPTURE.to_string().as_str()));
        assert!(HELP_BODY.contains(hk::DEFAULT_RELEASE.to_string().as_str()));
    }

    /// hotkey-config A3：helper 把配置里的自定义 spec 无损转成 hook 数字对。
    #[test]
    fn hotkey_config_from_app_maps_custom_specs() {
        let mut c = AppConfig::default();
        c.hotkeys.capture = hotkey::spec::parse("Ctrl+Alt+Shift+K").unwrap();
        c.hotkeys.release = hotkey::spec::parse("Alt+X").unwrap();
        let shared = hotkey_config_from_app(&c);
        assert_eq!(shared.capture().mods, c.hotkeys.capture.mods);
        assert_eq!(shared.capture().vk, c.hotkeys.capture.vk);
        assert_eq!(shared.release().mods, c.hotkeys.release.mods);
        assert_eq!(shared.release().vk, c.hotkeys.release.vk);
    }

    // ===================== hotkey-config A7：主循环接线纯逻辑回归 =====================

    /// A7 四种决策输入：与另一项冲突 / 与当前相同（Noop）/ capture 提交 / release 提交。
    #[test]
    fn decide_hotkey_commit_covers_four_cases() {
        use super::{decide_hotkey_commit, CommitDecision, HotkeySlot};
        let cap = hotkey::spec::parse("Alt+Shift+Z").unwrap();
        let rel = hotkey::spec::parse("Alt+Shift+Q").unwrap();
        let other = hotkey::spec::parse("Ctrl+Alt+K").unwrap();

        // ① 候选与另一项（release）相同 → Conflict，不写入。
        assert_eq!(
            decide_hotkey_commit((cap, rel), HotkeySlot::Capture, rel),
            CommitDecision::Conflict
        );
        // ② 候选与当前项相同 → Noop。
        assert_eq!(
            decide_hotkey_commit((cap, rel), HotkeySlot::Capture, cap),
            CommitDecision::Noop
        );
        // ③ 新组合改接管 → Commit(Capture, other)。
        assert_eq!(
            decide_hotkey_commit((cap, rel), HotkeySlot::Capture, other),
            CommitDecision::Commit(HotkeySlot::Capture, other)
        );
        // ④ 新组合改释放 → Commit(Release, other)；注意此时「另一项」是 capture，不冲突。
        assert_eq!(
            decide_hotkey_commit((cap, rel), HotkeySlot::Release, other),
            CommitDecision::Commit(HotkeySlot::Release, other)
        );
    }

    /// A7：改释放键时若候选 == 接管键，同样判冲突（对称方向）。
    #[test]
    fn decide_hotkey_commit_release_vs_capture_conflict() {
        use super::{decide_hotkey_commit, CommitDecision, HotkeySlot};
        let cap = hotkey::spec::parse("Alt+Shift+Z").unwrap();
        assert_eq!(
            decide_hotkey_commit((cap, cap), HotkeySlot::Release, cap),
            CommitDecision::Conflict,
            "release 候选 == capture 时必须冲突"
        );
    }

    /// A7：pair_with_slot 只替换指定槽位，另一项保持。
    #[test]
    fn pair_with_slot_replaces_only_target() {
        use super::{pair_with_slot, HotkeySlot};
        let cap = hotkey::spec::parse("Alt+Shift+Z").unwrap();
        let rel = hotkey::spec::parse("Alt+Shift+Q").unwrap();
        let new_spec = hotkey::spec::parse("Ctrl+Alt+K").unwrap();
        assert_eq!(pair_with_slot((cap, rel), HotkeySlot::Capture, new_spec), (new_spec, rel));
        assert_eq!(pair_with_slot((cap, rel), HotkeySlot::Release, new_spec), (cap, new_spec));
    }

    /// A7：apply_pair_to_config 正确写回且准确报告是否变化。
    #[test]
    fn apply_pair_to_config_reports_change() {
        use super::apply_pair_to_config;
        let mut cfg = AppConfig::default();
        let cap = cfg.hotkeys.capture;
        let rel = cfg.hotkeys.release;
        let new_spec = hotkey::spec::parse("Ctrl+Alt+K").unwrap();

        // 相同 pair → 无变化。
        assert!(!apply_pair_to_config(&mut cfg, (cap, rel)));
        // 只改 capture → 有变化，release 不变。
        assert!(apply_pair_to_config(&mut cfg, (new_spec, rel)));
        assert_eq!(cfg.hotkeys.capture, new_spec);
        assert_eq!(cfg.hotkeys.release, rel);
    }

    /// A7：重入保护——弹窗已开或事务进行中都应忽略再次点击。
    #[test]
    fn should_ignore_config_click_reentrancy() {
        use super::should_ignore_config_click;
        assert!(!should_ignore_config_click(false, false), "空闲时必须允许");
        assert!(should_ignore_config_click(true, false), "事务中忽略");
        assert!(should_ignore_config_click(false, true), "弹窗开时忽略");
        assert!(should_ignore_config_click(true, true), "两者都真时忽略");
    }

    /// A7：apply_pair_to_hook 原子写回后钩子两个槽位都可见新值（即时生效）。
    #[cfg(windows)]
    #[test]
    fn apply_pair_to_hook_updates_both_slots() {
        use super::apply_pair_to_hook;
        let shared = hotkey_config_from_app(&AppConfig::default());
        let cap = hotkey::spec::parse("Ctrl+Alt+N").unwrap();
        let rel = hotkey::spec::parse("Ctrl+Alt+M").unwrap();
        apply_pair_to_hook(&shared, (cap, rel));
        assert_eq!(shared.capture().mods, cap.mods);
        assert_eq!(shared.capture().vk, cap.vk);
        assert_eq!(shared.release().mods, rel.mods);
        assert_eq!(shared.release().vk, rel.vk);
    }

    /// CLI 解析 + `--no-suppress` 优先级：命令行永远高于配置文件。
    #[test]
    fn cli_parsing_and_suppress_priority() {
        let args: Vec<String> = ["--secs", "15", "--no-suppress", "--config", "C:/tmp/c.toml",
                                 "--log-level", "debug"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let cli = parse_cli_from(&args);
        assert_eq!(cli.secs, Some(15));
        assert!(cli.no_suppress);
        assert_eq!(cli.config, Some(PathBuf::from("C:/tmp/c.toml")));
        assert_eq!(cli.log_level.as_deref(), Some("debug"));
        assert!(!effective_suppress(true, cli.no_suppress), "--no-suppress 必须赢");
        assert!(!effective_suppress(false, true));
        assert!(effective_suppress(true, false), "config=true 且无开关 → 屏蔽");
        assert!(!effective_suppress(false, false));
        // 裸数字仍兼容 7.6 的冒烟用法
        assert_eq!(parse_cli_from(&["30".to_string()]).secs, Some(30));
        assert_eq!(parse_cli_from(&[]).secs, None);
    }

    // ===================== 8.6 版本/帮助/CLI 收口回归 =====================

    /// 版本行必须同时带 workspace 版本与编译期注入的构建日期（不是写死的 phase 号）。
    #[test]
    fn version_line_is_compiled_in_and_dated() {
        assert!(
            VERSION_LINE.starts_with(concat!("zkey ", env!("CARGO_PKG_VERSION"), " (build ")),
            "VERSION_LINE = {VERSION_LINE}"
        );
        assert!(VERSION_LINE.contains(env!("BUILD_DATE")));
        assert!(VERSION_LINE.ends_with(", windows-x86_64)"));
    }

    /// help 必须列出全部实装开关 + 关键运行契约（防 README / 代码漂移）。
    #[test]
    fn help_lists_all_supported_flags_and_contracts() {
        let h = help_text();
        for flag in [
            "--secs",
            "--no-suppress",
            "--config",
            "--log-level",
            "--log-file",
            "--version",
            "--help",
        ] {
            assert!(h.contains(flag), "--help 缺少开关 {flag}");
        }
        for key in [
            "%APPDATA%",
            "Alt+Shift+Z",
            "Alt+Shift+Q",
            "ZKey",
            "WARN",
        ] {
            assert!(h.contains(key), "--help 缺少说明 {key}");
        }
        assert!(h.starts_with(VERSION_LINE), "帮助首行必须是版本行");
    }

    /// `--version` / `--help` 早期分类：任何位置命中都短路，普通参数不误判。
    #[test]
    fn early_args_classification_is_side_effect_free() {
        let s = |a: &[&str]| -> Vec<String> { a.iter().map(|x| x.to_string()).collect() };
        assert_eq!(classify_early_args(&s(&["--version"])), EarlyAction::ShowVersion);
        assert_eq!(classify_early_args(&s(&["-V"])), EarlyAction::ShowVersion);
        assert_eq!(classify_early_args(&s(&["--help"])), EarlyAction::ShowHelp);
        assert_eq!(classify_early_args(&s(&["-h"])), EarlyAction::ShowHelp);
        assert_eq!(
            classify_early_args(&s(&["--secs", "8", "--config", "C:/tmp/c.toml"])),
            EarlyAction::Run
        );
        assert_eq!(classify_early_args(&s(&[])), EarlyAction::Run);
        // 版本优先于帮助（先遇到的语义明确，避免两行输出混在一起）
        assert_eq!(
            classify_early_args(&s(&["--help", "--version"])),
            EarlyAction::ShowVersion
        );
        assert!(!run_early_action(EarlyAction::Run));
    }

    /// 8.6 新增 `--log-file`（8.4 起真正写文件 + 轮转，不再只覆盖配置值）。
    #[test]
    fn cli_log_file_override_parses() {
        let args: Vec<String> = ["--log-file", "C:/logs/pc.log", "--secs", "3"]
            .iter()
            .map(|x| x.to_string())
            .collect();
        let cli = parse_cli_from(&args);
        assert_eq!(cli.log_file.as_deref(), Some("C:/logs/pc.log"));
        assert_eq!(cli.secs, Some(3));
        assert_eq!(parse_cli_from(&[]).log_file, None);
    }

    /// 8.11：GUI 双击启动（无 stdout）才自动落文件日志；用户显式配置或
    /// 终端/重定向启动（有 stdout）都必须保持原有行为，不能偷偷改配置。
    #[test]
    fn fallback_log_file_only_when_no_stdout_and_unconfigured() {
        assert!(need_fallback_log_file(false, ""));
        assert!(need_fallback_log_file(false, "   "));
        assert!(!need_fallback_log_file(false, "C:/logs/pc.log"));
        assert!(!need_fallback_log_file(true, ""));
        assert!(!need_fallback_log_file(true, "C:/logs/pc.log"));
        // 默认日志与 config.toml 同目录（%APPDATA%\ZKey\）。
        assert_eq!(
            default_log_file_path().file_name().unwrap(),
            "zkey.log"
        );
    }

    // ===================== 8.4 分级映射回归 =====================

    /// 关键兼容性：默认 Info 下必须还能看到「BLE 状态变化」那一帧 Link，
    /// 否则 8.8 前置环境表 / README §2.3 的 `Link(BleLink c=true e=true)` 判据会消失；
    /// 而重复 PONG 保持 DEBUG，不能刷屏。
    #[test]
    fn link_level_lifts_ble_change_but_keeps_repeats_debug() {
        let ble_ok = LinkEvent::BleLink {
            connected: true,
            encrypted: true,
        };
        let ble_degraded = LinkEvent::BleLink {
            connected: true,
            encrypted: false,
        };
        let ble_off = LinkEvent::BleLink {
            connected: false,
            encrypted: false,
        };
        let nack = LinkEvent::Nack { err: 0x05, orig_cmd: 0x01 };
        let unexpected = LinkEvent::Unexpected { cmd: 0xEE };

        assert_eq!(link_level(&ble_ok, true), Level::Info);
        assert_eq!(link_level(&ble_ok, false), Level::Debug);
        assert_eq!(link_level(&ble_off, true), Level::Info);
        assert_eq!(link_level(&ble_off, false), Level::Debug);
        // 加密降级即使"未变化"也必须 WARN（8.1 真机教训）。
        assert_eq!(link_level(&ble_degraded, true), Level::Warn);
        assert_eq!(link_level(&ble_degraded, false), Level::Warn);
        assert_eq!(link_level(&nack, false), Level::Warn);
        assert_eq!(link_level(&unexpected, false), Level::Warn);
    }

    /// `last_ble` 去重：连续相同状态只有第一帧被判为变化。
    #[test]
    fn emit_link_state_dedup_tracks_connected_encrypted() {
        let mut last = None;
        let ev = LinkEvent::BleLink { connected: true, encrypted: true };
        assert_eq!(link_level(&ev, is_ble_change(&ev, &mut last)), Level::Info);
        assert_eq!(link_level(&ev, is_ble_change(&ev, &mut last)), Level::Debug);
        assert_eq!(link_level(&ev, is_ble_change(&ev, &mut last)), Level::Debug);
        let degraded = LinkEvent::BleLink { connected: true, encrypted: false };
        assert_eq!(link_level(&degraded, is_ble_change(&degraded, &mut last)), Level::Warn);
    }

    /// `[serial]` → WorkerConfig：VID/PID/波特率/重连参数全部贯通；pid=0 → None。
    #[test]
    fn worker_config_maps_serial_fields() {
        let mut c = AppConfig::default();
        c.serial.vid = 0x1A86;
        c.serial.pid = 0;
        c.serial.baud = 115_200;
        c.serial.max_retries = 2;
        c.serial.retry_delay_ms = 250;
        let w = worker_config(&c);
        assert_eq!(w.vid, 0x1A86);
        assert_eq!(w.require_pid, None, "pid=0 表示只按 VID 过滤");
        assert_eq!(w.baud, 115_200);
        assert_eq!(w.max_retries, 2);
        assert_eq!(w.retry_delay_ms, 250);
        assert_eq!(worker_config(&AppConfig::default()), WorkerConfig::default());
    }

    /// `[input]` → TranslatorConfig：除 move_scale 外全部贯通；enable_consumer 恒 false。
    #[test]
    fn translator_config_maps_input_fields() {
        let mut c = AppConfig::default();
        c.input.move_scale_permille = 1_500;
        c.input.wheel_divisor = 100;
        c.input.forward_gui = true;
        c.input.forward_lock = false;
        let t = translator_config(&c);
        assert!((t.move_scale - 1.5).abs() < 1e-6);
        assert_eq!(t.wheel_divisor, 100);
        assert!(t.forward_gui);
        assert!(!t.forward_lock);
        assert!(!t.enable_consumer);
        assert_eq!(t.max_split_segments, TranslatorConfig::default().max_split_segments);
        assert_eq!(translator_config(&AppConfig::default()), TranslatorConfig::default());
    }

    /// 心跳配置真的进 Runtime：默认 2000ms 与自定义 500ms 的 should_ping 边界不同。
    #[test]
    fn runtime_heartbeat_uses_config_interval() {
        let d = AppConfig::default();
        let mut rt_default = Runtime::with_config(
            translator_config(&d),
            Heartbeat::new(d.serial.heartbeat_interval_ms, d.serial.heartbeat_timeout_ms),
        );
        // arm 由 UsbConnected 事件触发（状态机 Effects），此处只验计时门控。
        let _ = rt_default.handle(AppEvent::UsbConnected, &mut FakeHost::default(), 0);
        assert!(!rt_default.should_ping(1_999));
        assert!(rt_default.should_ping(2_000));

        let mut c = d.clone();
        c.serial.heartbeat_interval_ms = 500;
        c.serial.heartbeat_timeout_ms = 1_000;
        let mut rt_fast = Runtime::with_config(
            translator_config(&c),
            Heartbeat::new(c.serial.heartbeat_interval_ms, c.serial.heartbeat_timeout_ms),
        );
        let _ = rt_fast.handle(AppEvent::UsbConnected, &mut FakeHost::default(), 0);
        assert!(rt_fast.should_ping(500), "自定义 interval 必须生效");
    }

    /// 写回失败只 WARN、不 panic（8.3 风险：%APPDATA% 不可写）。
    #[test]
    fn save_config_never_panics_on_unwritable_path() {
        let bad = PathBuf::from("Z:/definitely/not/writable/zkey/config.toml");
        save_config(&bad, &AppConfig::default());
        // 走到这里即通过：实现里任何 IO 错误都被降级为 WARN。
    }

    /// HKCU Run 写/删往返。**默认忽略**：这条会短暂改动当前用户的注册表值，
    /// 因此只在真机手动执行，且无论断言成败都先把原状态恢复回去。
    ///
    /// ```bash
    /// cargo test -p pc-remote --bin pc-remote autostart_roundtrip -- --ignored
    /// ```
    #[test]
    #[ignore = "会短暂写入 HKCU Run（自动恢复）；仅真机手动执行"]
    fn autostart_roundtrip_restores_original_state() {
        let exe = env::current_exe().unwrap();
        let before = autostart::is_enabled().expect("读取 HKCU Run 必须成功（HKCU 不需要管理员）");
        // 刻意把「恢复」放在所有断言之前：即使断言失败也不留注册表副作用。
        let write = autostart::set_enabled(!before, &exe);
        let mid = autostart::is_enabled();
        let restore = autostart::set_enabled(before, &exe);
        let after = autostart::is_enabled();
        write.expect("写入/删除 Run 值失败");
        restore.expect("恢复原始 Run 状态失败");
        assert_eq!(mid.unwrap(), !before, "写入后状态必须翻转");
        assert_eq!(after.unwrap(), before, "结束后必须回到原始状态");
    }
}
