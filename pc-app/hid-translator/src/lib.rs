//! # hid-translator —— 输入事件 → 串口帧（HID 用法码 / 相对位移 / 消费键映射）
//!
//! 纯逻辑 crate，**零 Windows 依赖**（plan §5.1 硬要求）：输入事件全部用 `vk: u16`
//! 纯数据与自带 `vk` 常量表达，不引用 `windows` crate 的 `VIRTUAL_KEY`。因此
//! Linux/macOS 也能 `cargo test`，CI 友好。
//!
//! ## 依赖方向（务必遵守）
//!
//! ```text
//! serial-protocol        （零依赖，协议单一事实来源）
//!       ▲
//!       │
//! hid-translator          ← 只依赖 serial-protocol；绝不依赖 state-machine
//!       ▲
//!       │
//!   pc-remote（阶段 7）
//! ```
//!
//! 本 crate 的产出是「帧（`serial_protocol::Encoded`）」而不是「字节」：所有帧都通过
//! `serial-protocol` 的类型化构造函数（`key_down_plain` / `mod_down` / `mouse_move` /
//! `wheel` / `release_all` …）生成，**禁止在各处手搓协议字节**——协议单一事实来源
//! 在 `serial-protocol`，这里只做「事件 → 帧序列」的翻译。
//!
//! ## 输入 / 输出契约
//!
//! - **输入**：纯数据 `InputEvent`（键盘 `KeyEvent` 或鼠标 `MouseEvent`），`vk: u16`
//!   是 Windows 虚拟键码，由阶段 6 的 `input-hook` 提供；本 crate 只认数字，不认类型。
//! - **输出**：`FrameBatch`——一次事件产出的帧批次，固定数组、无堆分配（与
//!   `serial-protocol` 风格一致），供阶段 7 逐个写入串口。
//! - **不变量**：
//!   1. `FrameBatch` 固定 `MAX_FRAMES_PER_EVENT = 8` 槽位，`push` 满后返回 `Err`，
//!      **绝不 panic**（阶段 6 高频钩子路径上也不能分配抖动 / 越界 panic）。
//!   2. 大位移鼠标事件由 PC 端**拆帧**（8 段 × 127 = 1016 / 事件上限），而非交给
//!      固件 `clamp_to_i8()` 钳位丢距离（phase3 附 2 已定）。
//!   3. `MAX_FRAMES_PER_EVENT >= Config::max_split_segments` 恒成立。
//!   4. 鼠标 Report Map 的 buttons 仅 3 位 → **X1/X2 侧键不转发**（见 4.4）。
//!   5. 默认 `enable_consumer = false`（见 4.5）；CONSUMER 帧固件当前会回 NACK。
//!
//! ## 与后续步骤的关系
//!
//! - 4.2 VK→HID 映射表 + 8 个修饰键识别（解锁本 crate 的核心逻辑）
//! - 4.3 键盘事件 → 帧序列（组合键 / 自动重复去重 / 6KRO / `reset()`）
//! - 4.4 鼠标：位移量化与拆帧 / 按键 / 滚轮
//! - 4.5 消费键 CONSUMER 映射（默认关闭）
//! - 4.9 全量 `cargo test` + `cargo tree` 复核零额外依赖

#![forbid(unsafe_code)]

use serial_protocol::{
    consumer, key_down_plain, key_up_plain, mod_down, mod_up, mouse_move, release_all,
};
// 公开重新导出协议帧类型（示例 / 阶段 7 兑现 Effect 时需构造 / 读取 Encoded）
pub use serial_protocol::Encoded;

// ---- VK → HID 映射（阶段 4.2）----
pub mod keys;
pub use keys::KeyAction;
pub use keys::forwardable;
pub use keys::map_vk;
pub use keys::vk;

// ---- 鼠标翻译（阶段 4.4）----
pub mod mouse;
pub use mouse::{scale_clamp, split_move, button_mask, MAX_MOVE, MAX_STEP};

// ---- 输入：纯数据，不含任何 Windows 类型 ----

/// 鼠标按键。`X1` / `X2` 侧键本阶段**不转发**（固件 Report Map buttons 仅 3 位）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// 键盘事件。`vk` 为 Windows 虚拟键码（`u16`，非 `windows` crate 类型）；
/// `extended` 对应 LL 钩子的 `KF_EXTENDED`，用于区分 RCtrl/RAlt/NumpadEnter 等扩展键。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyEvent {
    Down { vk: u16, extended: bool },
    Up { vk: u16, extended: bool },
}

/// 鼠标事件。`dx/dy` 像素相对量；`Wheel::delta` 为 Windows 原始 delta（通常 ±120 / notch）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseEvent {
    Move { dx: i32, dy: i32 },
    Button { button: MouseButton, down: bool },
    Wheel { delta: i32 },
    /// 横向滚轮（触控板两指左右滑动 / `WM_MOUSEHWHEEL`）。`delta` 语义同 `Wheel`，
    /// 但映射到 HID AC Pan（横向），对应固件 `WHEEL_H` 命令。阶段 8 新增。
    WheelH { delta: i32 },
}

/// 统一输入事件
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
}

// ---- 输出：帧批次（固定数组，无堆分配）----

/// 单次事件最多产出的帧数（大位移拆帧上限）。
pub const MAX_FRAMES_PER_EVENT: usize = 8;

/// `FrameBatch::push` 满槽时返回。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BatchFull;

/// 一次输入事件翻译出的帧批次（固定数组，无堆分配）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FrameBatch {
    pub frames: [Encoded; MAX_FRAMES_PER_EVENT],
    pub len: usize,
}

impl FrameBatch {
    pub const fn new() -> Self {
        FrameBatch {
            frames: [Encoded {
                len: 0,
                buf: [0u8; serial_protocol::MAX_FRAME],
            }; MAX_FRAMES_PER_EVENT],
            len: 0,
        }
    }

    /// 追加一帧；槽满返回 `Err(BatchFull)`，绝不 panic。
    pub fn push(&mut self, e: Encoded) -> Result<(), BatchFull> {
        if self.len >= MAX_FRAMES_PER_EVENT {
            return Err(BatchFull);
        }
        self.frames[self.len] = e;
        self.len += 1;
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Encoded> {
        self.frames[..self.len].iter()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for FrameBatch {
    fn default() -> Self {
        Self::new()
    }
}

// ---- 配置 ----

/// 翻译器配置（默认值见 `Config::default`）。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Config {
    /// 位移缩放（默认 1.0；阶段 6 按手机手感调）。
    pub move_scale: f32,
    /// 拆帧上限（默认 8，≤ MAX_FRAMES_PER_EVENT）。
    pub max_split_segments: usize,
    /// 是否转发 Win 键（默认 false，见 plan §3.5）。
    pub forward_gui: bool,
    /// 是否转发锁键（Caps / Num / Scroll）。**默认 true**（阶段 7 长测 fix）：
    /// 捕获态下 PC 自身被屏蔽、只有手机在打字，大小写/数字锁/滚动锁完全由手机自身状态决定，
    /// 转发锁键 HID 码（0x39 / 0x53 / 0x47）让手机逐次对齐；不存在 PC/手机 desync。
    /// 设为 false 可回退到「恒不转发」旧行为。
    pub forward_lock: bool,
    /// 是否产 CONSUMER 帧（默认 false，见 4.5）。
    ///
    /// ⚠️ 启用条件（固件侧尚未实现 CONSUMER，打开只会得到一串 NACK 噪声）：
    /// 1. 固件 Report Map 加 Consumer Control collection；
    /// 2. `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=4`（默认 3 已满：键盘输入/LED 输出/鼠标输入）；
    /// 3. **手机忘记设备重配对**（HID 描述符变更后旧配对失效）。
    ///
    /// 保留映射是为了阶段 6 需要媒体键时只改这一个 bool，不必重新设计。
    pub enable_consumer: bool,
    /// 滚轮除数（默认 120 = WHEEL_DELTA）。
    pub wheel_divisor: i32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            move_scale: 1.0,
            max_split_segments: MAX_FRAMES_PER_EVENT,
            forward_gui: false,
            forward_lock: true,
            enable_consumer: false,
            wheel_divisor: 120,
        }
    }
}

/// 运行统计（供阶段 7 日志 / 诊断）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Stats {
    pub dropped_unsupported: u64,
    pub dropped_kbd_full: u64,
    pub split_segments: u64,
    /// 位移被 `MAX_MOVE` 钳位丢弃的量（沿最大轴的幅值，阶段 4.4）。
    pub split_dropped: u64,
    /// 媒体键在 `enable_consumer=false`（默认）时被丢弃的计数（阶段 4.5）。
    /// 单独计数，避免污染 `dropped_unsupported`（后者仅指 Win/锁键/未知 VK）。
    pub dropped_consumer: u64,
}

// ---- 翻译器（核心逻辑在 4.2–4.5 实现）----

/// 本地「按下普通键」槽位数（6KRO，与固件 6 键槽一致；phase3 §3.5）。
const MAX_PRESSED_KEYS: usize = 6;

/// 输入事件 → 帧序列的翻译器。
///
/// 持有本地「按下键集合 + 修饰键状态 + **滚轮累积量** + 统计计数」，保证「松开即释放、
/// 组合键不丢修饰位、触控板小 delta 也能累积成整数格滚动」。
///
/// ⚠️ **契约决策 5（phase3 §3.1 / serial-protocol 文档）在此落地**：普通键帧恒用
/// `key_down_plain` / `key_up_plain`（`mod=0x00`），修饰键帧用 `mod_down` / `mod_up`
/// （`kc=0x00`）。`mods` 字段仅作本地诊断 / `mods_view()`，**绝不**塞进普通键帧——
/// 否则固件 `&=~` 会在松普通键时把仍按住的 Ctrl 一起清掉（阶段 3.7 实测坑）。
pub struct Translator {
    cfg: Config,
    /// 当前按住的修饰键位掩码（本地视图，仅诊断用，不进入帧）
    mods: u8,
    /// 6KRO 按下普通键槽位，`0` 表示空槽（HID keycode 0x00 为「无键」，本工程不使用）
    pressed: [u8; MAX_PRESSED_KEYS],
    /// 纵向滚轮跨事件累积量（阶段 8）：触控板小 delta 在此累加，每满 `wheel_divisor` 产 1 格。
    wheel_acc: i32,
    /// 横向滚轮（AC Pan）跨事件累积量（阶段 8）。
    wheel_h_acc: i32,
    stats: Stats,
}

impl Translator {
    pub fn new(cfg: Config) -> Self {
        Translator {
            cfg,
            mods: 0,
            pressed: [0u8; MAX_PRESSED_KEYS],
            wheel_acc: 0,
            wheel_h_acc: 0,
            stats: Stats::default(),
        }
    }

    /// 翻译一次输入事件。返回本次事件应写入串口的帧批次（可能为空）。
    pub fn translate(&mut self, ev: InputEvent) -> FrameBatch {
        let mut batch = FrameBatch::new();
        match ev {
            InputEvent::Key(KeyEvent::Down { vk, extended }) => {
                let action = map_vk(vk, extended);
                // 不转发策略（Win 默认 / 锁键(when forward_lock=false) / Unsupported）：计一次 dropped_unsupported，无帧
                if !forwardable(action, self.cfg.forward_gui, self.cfg.forward_lock) {
                    self.stats.dropped_unsupported += 1;
                    return batch;
                }
                match action {
                    KeyAction::Modifier(m) => {
                        self.mods |= m;
                        let _ = batch.push(mod_down(m));
                    }
                    KeyAction::Key(kc) => {
                        if self.add_key(kc) {
                            let _ = batch.push(key_down_plain(kc));
                        }
                    }
                    KeyAction::Consumer(u) => {
                        if self.cfg.enable_consumer {
                            let _ = batch.push(consumer(u));
                        } else {
                            // 默认关闭：媒体键不产帧，单独计数（不污染 dropped_unsupported）
                            self.stats.dropped_consumer += 1;
                        }
                    }
                    KeyAction::Unsupported => unreachable!("已在不转发分支拦截"),
                }
            }
            InputEvent::Key(KeyEvent::Up { vk, extended }) => {
                let action = map_vk(vk, extended);
                if !forwardable(action, self.cfg.forward_gui, self.cfg.forward_lock) {
                    return batch; // 不重复计数：down 已记过
                }
                match action {
                    KeyAction::Modifier(m) => {
                        // 镜像 down 无条件发 up 帧（固件对释放未按位是幂等 no-op）；
                        // `mods` 仅本地诊断，清除幂等。
                        self.mods &= !m;
                        let _ = batch.push(mod_up(m));
                    }
                    KeyAction::Key(kc) => {
                        // 无条件发 up 帧（规格 golden：孤立 up 也产帧）；remove_key 仅在已跟踪时释放槽位
                        let _ = batch.push(key_up_plain(kc));
                        self.remove_key(kc);
                    }
                    KeyAction::Consumer(_) => {
                        // 消费键是「按下即触发」语义（无 UP）：Up 事件恒不产帧，
                        // 即便 enable_consumer=true 也不补发（固件 CONSUMER 为瞬时 usage）。
                    }
                    KeyAction::Unsupported => unreachable!("已在不转发分支拦截"),
                }
            }
            InputEvent::Mouse(MouseEvent::Move { dx, dy }) => {
                // 4.4 位移：缩放 → 钳位 → 拆帧（PC 端做，非固件钳位）
                let (cdx, cdy, dropped) = scale_clamp(dx, dy, self.cfg.move_scale);
                self.stats.split_dropped += dropped;
                let (segs, n) = mouse::compute_segments(cdx, cdy, self.cfg.max_split_segments);
                self.stats.split_segments += n as u64;
                for &(sx, sy) in &segs[..n] {
                    // buttons 恒传 0（拖拽状态由 MOUSE_BTN 帧维护在固件侧，见 mouse.rs）
                    let _ = batch.push(mouse_move(0, sx as i16, sy as i16));
                }
            }
            InputEvent::Mouse(MouseEvent::Button { button, down }) => {
                // X1/X2 → Unsupported（固件 Report Map buttons 仅 3 位），计 dropped_unsupported
                if !mouse::push_button(&mut batch, button, down) {
                    self.stats.dropped_unsupported += 1;
                }
            }
            InputEvent::Mouse(MouseEvent::Wheel { delta }) => {
                // 阶段 8：触控板两指滑动产生大量 <120 的小 delta，直接 `delta/120` 向零截断
                // 会全变 0 → 手机收不到滚动。改为**跨事件累积**：累加 raw delta，每满
                // `wheel_divisor` 产 1 格 notch，余数留在 `wheel_acc` 供后续事件继续累积。
                // 这样鼠标（精确 ±120/格）与触控板（细碎小 delta）都能正确还原滚动总量。
                self.wheel_acc += delta;
                let notch = self.wheel_acc / self.cfg.wheel_divisor;
                if notch != 0 {
                    self.wheel_acc -= notch * self.cfg.wheel_divisor;
                    mouse::push_wheel_notch(&mut batch, notch);
                }
            }
            InputEvent::Mouse(MouseEvent::WheelH { delta }) => {
                // 横向滚轮（AC Pan）：与纵向同构，累积到 `wheel_h_acc`。
                self.wheel_h_acc += delta;
                let notch = self.wheel_h_acc / self.cfg.wheel_divisor;
                if notch != 0 {
                    self.wheel_h_acc -= notch * self.cfg.wheel_divisor;
                    mouse::push_wheel_notch_h(&mut batch, notch);
                }
            }
        }
        batch
    }

    /// 清空本地状态并返回 `[RELEASE_ALL]`（供阶段 6 按 Q / 阶段 7 USB 断连调用）。
    pub fn reset(&mut self) -> FrameBatch {
        self.mods = 0;
        self.pressed = [0u8; MAX_PRESSED_KEYS];
        self.wheel_acc = 0;
        self.wheel_h_acc = 0;
        let mut b = FrameBatch::new();
        let _ = b.push(release_all());
        b
    }

    /// 当前按住的普通键数量（6KRO 槽占用）。
    pub fn pressed_count(&self) -> usize {
        self.pressed.iter().filter(|&&k| k != 0).count()
    }

    /// 本地修饰键位掩码视图（诊断 / 测试用，不进入帧）。
    pub fn mods_view(&self) -> u8 {
        self.mods
    }

    /// 运行时修改位移缩放（阶段 8：托盘菜单调鼠标速度）。
    ///
    /// 与 `Config::move_scale` 同源 —— 缩放始终由 `scale_clamp` 施加，这里只换系数，
    /// 保证「缩放后再钳位（`MAX_MOVE`）」的既有语义不被绕过。
    pub fn set_move_scale(&mut self, s: f32) {
        self.cfg.move_scale = s;
    }

    /// 当前位移缩放（诊断 / 测试用）。
    pub fn move_scale(&self) -> f32 {
        self.cfg.move_scale
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// 维护 6KRO 槽：已按 → 返回 false（自动重复去重，不产帧）；
    /// 第 7 个不同键 → 丢弃并返回 false（`dropped_kbd_full += 1`）。
    fn add_key(&mut self, kc: u8) -> bool {
        if self.pressed.contains(&kc) {
            return false; // 自动重复去重
        }
        if self.pressed_count() >= MAX_PRESSED_KEYS {
            self.stats.dropped_kbd_full += 1;
            return false;
        }
        for slot in self.pressed.iter_mut() {
            if *slot == 0 {
                *slot = kc;
                return true;
            }
        }
        self.stats.dropped_kbd_full += 1; // 理论不可达（count<6 必有余槽）
        false
    }

    /// 移除一个已按键；不在槽中返回 false（不产帧）。
    fn remove_key(&mut self, kc: u8) -> bool {
        for slot in self.pressed.iter_mut() {
            if *slot == kc {
                *slot = 0;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_batch_push_until_full() {
        let mut b = FrameBatch::new();
        for _ in 0..MAX_FRAMES_PER_EVENT {
            assert!(b.push(serial_protocol::release_all()).is_ok());
        }
        assert_eq!(b.len, MAX_FRAMES_PER_EVENT);
        assert!(b.push(serial_protocol::release_all()).is_err());
        assert_eq!(b.iter().count(), MAX_FRAMES_PER_EVENT);
    }

    #[test]
    fn frame_batch_default_is_empty() {
        let b = FrameBatch::new();
        assert!(b.is_empty());
    }

    #[test]
    fn config_defaults_match_contract() {
        let c = Config::default();
        assert_eq!(c.move_scale, 1.0);
        assert_eq!(c.max_split_segments, MAX_FRAMES_PER_EVENT);
        assert!(!c.forward_gui);
        assert!(c.forward_lock); // 阶段 7 长测 fix：默认转发锁键（修复手机无法锁定大写）
        assert!(!c.enable_consumer);
        assert_eq!(c.wheel_divisor, 120);
        assert!(c.max_split_segments <= MAX_FRAMES_PER_EVENT);
    }

    // ===================== 4.3 键盘翻译 =====================

    use serial_protocol::{mod_down, modifier};

    fn hex_of(e: &Encoded) -> String {
        e.as_hex()
    }

    #[test]
    fn key_a_down_hex() {
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_A,
            extended: false,
        }));
        assert_eq!(b.len, 1);
        assert_eq!(hex_of(&b.frames[0]), "AA 01 02 00 04 AD");
    }

    #[test]
    fn key_a_up_hex() {
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_A,
            extended: false,
        }));
        assert_eq!(b.len, 1);
        assert_eq!(hex_of(&b.frames[0]), "AA 02 02 00 04 AE");
    }

    #[test]
    fn ctrl_c_four_frames_match_golden() {
        let mut t = Translator::new(Config::default());
        let mut seq = vec![t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LCONTROL,
            extended: false,
        }))];
        seq.push(t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_C,
            extended: false,
        })));
        seq.push(t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_C,
            extended: false,
        })));
        seq.push(t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_LCONTROL,
            extended: false,
        })));
        let hexes: Vec<String> = seq.iter().flat_map(|b| b.iter().map(hex_of)).collect();
        assert_eq!(
            hexes,
            vec![
                "AA 01 02 01 00 A8",
                "AA 01 02 00 06 AF",
                "AA 02 02 00 06 AC",
                "AA 02 02 01 00 AB",
            ]
        );
    }

    #[test]
    fn combo_plain_key_frame_keeps_mod_zero() {
        // Ctrl down → Shift down → A down：第三帧仍是 mod=0x00, kc=0x04
        let mut t = Translator::new(Config::default());
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LCONTROL,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LSHIFT,
            extended: false,
        }));
        let b = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_A,
            extended: false,
        }));
        assert_eq!(hex_of(&b.frames[0]), "AA 01 02 00 04 AD");
    }

    #[test]
    fn releasing_plain_key_does_not_clear_mods() {
        // 上一条之后发 A up，再断言 mods 仍是 LCTRL|LSHIFT（回归阶段 3.7 坑）
        let mut t = Translator::new(Config::default());
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LCONTROL,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LSHIFT,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_A,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_A,
            extended: false,
        }));
        assert_eq!(t.mods_view(), modifier::LCTRL | modifier::LSHIFT);
    }

    #[test]
    fn auto_repeat_dedup() {
        // A down ×5 → 只产 1 帧；A up → 1 帧；再 A down → 又 1 帧
        let mut t = Translator::new(Config::default());
        let mut frames = 0;
        for _ in 0..5 {
            frames += t
                .translate(InputEvent::Key(KeyEvent::Down {
                    vk: vk::VK_A,
                    extended: false,
                }))
                .len;
        }
        assert_eq!(frames, 1);
        let up = t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_A,
            extended: false,
        }));
        assert_eq!(up.len, 1);
        let down_again = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_A,
            extended: false,
        }));
        assert_eq!(down_again.len, 1);
    }

    #[test]
    fn six_kro_limit_and_recovery() {
        // 连按 7 个不同键 → 前 6 帧 + 第 7 个 dropped_kbd_full==1、batch 为空
        let mut t = Translator::new(Config::default());
        let vks = [
            vk::VK_A, vk::VK_B, vk::VK_C, vk::VK_D, vk::VK_E, vk::VK_F, vk::VK_G,
        ];
        let mut produced = 0;
        for &vk in &vks {
            produced += t
                .translate(InputEvent::Key(KeyEvent::Down {
                    vk,
                    extended: false,
                }))
                .len;
        }
        assert_eq!(produced, 6);
        assert_eq!(t.stats().dropped_kbd_full, 1);
        assert_eq!(t.pressed_count(), 6);
        // 松开 1 个后再按第 7 个 → 正常产帧
        t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_A,
            extended: false,
        }));
        let r = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_G,
            extended: false,
        }));
        assert_eq!(r.len, 1);
        assert_eq!(t.stats().dropped_kbd_full, 1); // 不再增长
        assert_eq!(t.pressed_count(), 6);
    }

    #[test]
    fn modifier_left_right_independent() {
        // LCtrl down → RCtrl down → LCtrl up → mods 只剩 RCTRL(0x10)
        let mut t = Translator::new(Config::default());
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LCONTROL,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_RCONTROL,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_LCONTROL,
            extended: false,
        }));
        assert_eq!(t.mods_view(), modifier::RCTRL);
    }

    #[test]
    fn win_key_default_blocked_but_gated() {
        // forward_gui=false（默认）→ 0 帧 + dropped_unsupported==1
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LWIN,
            extended: false,
        }));
        assert_eq!(b.len, 0);
        assert_eq!(t.stats().dropped_unsupported, 1);
        // forward_gui=true → 1 帧 mod_down(0x08)
        let mut t2 = Translator::new(Config {
            forward_gui: true,
            ..Config::default()
        });
        let b2 = t2.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LWIN,
            extended: false,
        }));
        assert_eq!(b2.len, 1);
        assert_eq!(hex_of(&b2.frames[0]), hex_of(&mod_down(modifier::LGUI)));
    }

    #[test]
    fn unknown_vk_dropped_no_panic() {
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: 0xE1,
            extended: false,
        }));
        assert_eq!(b.len, 0);
        assert_eq!(t.stats().dropped_unsupported, 1);
    }

    #[test]
    fn reset_releases_all_and_clears_state() {
        // 按住 3 键后 reset() → [AA 07 00 AD] 且 pressed_count==0、mods==0
        let mut t = Translator::new(Config::default());
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_LCONTROL,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_A,
            extended: false,
        }));
        t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_B,
            extended: false,
        }));
        let b = t.reset();
        assert_eq!(b.len, 1);
        assert_eq!(hex_of(&b.frames[0]), "AA 07 00 AD");
        assert_eq!(t.pressed_count(), 0);
        assert_eq!(t.mods_view(), 0);
    }

    #[test]
    fn translate_never_overflows_batch() {
        // 连续按 8 个不同普通键，必触发 6KRO 上限（dropped_kbd_full>=1）；
        // 同时每批帧数恒 <= MAX_FRAMES_PER_EVENT（不 panic）。
        let mut t = Translator::new(Config::default());
        let vks = [
            vk::VK_A,
            vk::VK_B,
            vk::VK_C,
            vk::VK_D,
            vk::VK_E,
            vk::VK_F,
            vk::VK_G,
            vk::VK_H,
        ];
        for vk in vks {
            let b = t.translate(InputEvent::Key(KeyEvent::Down {
                vk,
                extended: false,
            }));
            assert!(b.len <= MAX_FRAMES_PER_EVENT, "batch len {} > max", b.len);
        }
        assert!(t.stats().dropped_kbd_full >= 1);
        // up 路径同样不越界（孤立 up 也产帧）
        for vk in vks {
            let b = t.translate(InputEvent::Key(KeyEvent::Up {
                vk,
                extended: false,
            }));
            assert!(b.len <= MAX_FRAMES_PER_EVENT);
        }
    }

    #[test]
    fn numpad_enter_via_extended_passes_through_translator() {
        // 经 translator 的 extended 路径：VK_RETURN+extended → HID 0x58（小键盘 Enter）
        let mut t = Translator::new(Config::default());
        let down = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_RETURN,
            extended: true,
        }));
        assert_eq!(down.len, 1);
        assert_eq!(hex_of(&down.frames[0]), hex_of(&key_down_plain(0x58)));
        let up = t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_RETURN,
            extended: true,
        }));
        assert_eq!(up.len, 1);
        assert_eq!(hex_of(&up.frames[0]), hex_of(&key_up_plain(0x58)));
    }

    #[test]
    fn lock_key_forwarded_by_default_and_blocked_when_disabled() {
        // 默认 forward_lock=true → CapsLock 转发为一次 key_down_plain(0x39)（golden AA 01 02 00 39 90）
        let mut t = Translator::new(Config::default());
        let down = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_CAPITAL,
            extended: false,
        }));
        assert_eq!(down.len, 1);
        assert_eq!(hex_of(&down.frames[0]), "AA 01 02 00 39 90");
        // 自动重复去重：按住期间重复 Down（无 Up）不重复产帧（手机按「首按」翻转一次 caps）
        let repeat = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_CAPITAL,
            extended: false,
        }));
        assert_eq!(repeat.len, 0);
        // Up 同样产帧（孤立 up 也产帧，golden：key_up_plain(0x39) → AA 02 02 00 39 93）
        let up = t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_CAPITAL,
            extended: false,
        }));
        assert_eq!(up.len, 1);
        assert_eq!(hex_of(&up.frames[0]), "AA 02 02 00 39 93");

        // forward_lock=false → 不转发、dropped_unsupported +1
        let mut t2 = Translator::new(Config {
            forward_lock: false,
            ..Config::default()
        });
        let blocked = t2.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_CAPITAL,
            extended: false,
        }));
        assert_eq!(blocked.len, 0);
        assert_eq!(t2.stats().dropped_unsupported, 1);
    }

    #[test]
    fn full_cycle_returns_clean_state() {
        // 按 A → 按 B → 放 A → 放 B：4 帧，结束后 pressed_count==0、mods==0
        let mut t = Translator::new(Config::default());
        let mut total = 0;
        total += t
            .translate(InputEvent::Key(KeyEvent::Down {
                vk: vk::VK_A,
                extended: false,
            }))
            .len;
        total += t
            .translate(InputEvent::Key(KeyEvent::Down {
                vk: vk::VK_B,
                extended: false,
            }))
            .len;
        total += t
            .translate(InputEvent::Key(KeyEvent::Up {
                vk: vk::VK_A,
                extended: false,
            }))
            .len;
        total += t
            .translate(InputEvent::Key(KeyEvent::Up {
                vk: vk::VK_B,
                extended: false,
            }))
            .len;
        assert_eq!(total, 4);
        assert_eq!(t.pressed_count(), 0);
        assert_eq!(t.mods_view(), 0);
    }

    // ===================== 4.4 鼠标翻译 =====================

    use serial_protocol::{mouse_btn, mouse_move, wheel, wheel_h};

    #[test]
    fn mouse_move_single_segment_matches_golden() {
        // dx=10,dy=0 → 1 帧，命中 phase3 附 1 golden
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 10, dy: 0 }));
        assert_eq!(b.len, 1);
        assert_eq!(hex_of(&b.frames[0]), "AA 03 05 00 0A 00 00 00 A6");
        assert_eq!(hex_of(&b.frames[0]), hex_of(&mouse_move(0, 10, 0)));
    }

    #[test]
    fn mouse_move_negative_dx_le_ok() {
        // dx=-20 → 1 帧，小端正确（EC FF）
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: -20, dy: 0 }));
        assert_eq!(b.len, 1);
        assert_eq!(hex_of(&b.frames[0]), hex_of(&mouse_move(0, -20, 0)));
        // 手工核对小端：dx=-20 = 0xFFEC（payload 从 index3 起，dx 在 [4..6]）
        assert_eq!(&b.frames[0].as_slice()[4..6], &[0xEC, 0xFF]);
    }

    #[test]
    fn split_boundary_127_128_negative128() {
        // dx=127 → 1 段(127)；dx=128 → 2 段(64,0)；dx=-128 → 2 段(-64,0)
        assert_eq!(split_move(127, 0, 8), vec![(127, 0)]);
        assert_eq!(split_move(128, 0, 8), vec![(64, 0), (64, 0)]);
        assert_eq!(split_move(-128, 0, 8), vec![(-64, 0), (-64, 0)]);
    }

    #[test]
    fn big_move_1000_eight_segments_exact() {
        // dx=1000 → 8 段(125,0)，总位移精确为 1000
        let segs = split_move(1000, 0, 8);
        assert_eq!(segs.len(), 8);
        assert!(segs.iter().all(|&(sx, _)| sx == 125));
        let sum: i32 = segs.iter().map(|&(sx, _)| sx as i32).sum();
        assert_eq!(sum, 1000);
    }

    #[test]
    fn big_move_1016_eight_segments() {
        // dx=1016 → 8 段(127,0)
        let segs = split_move(1016, 0, 8);
        assert_eq!(segs.len(), 8);
        assert!(segs.iter().all(|&(sx, _)| sx == 127));
    }

    #[test]
    fn overscale_clamp_records_dropped_and_caps_segments() {
        // dx=5000 → 钳到 1016 → 8 段(127,0)；split_dropped == 3984
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 5000, dy: 0 }));
        assert_eq!(b.len, 8);
        assert!(b.iter().all(|e| e.as_slice()[4..6] == [0x7F, 0x00])); // 每段 dx=127（[4..6] 为 dx 小端）
        assert_eq!(t.stats().split_dropped, 3984);
    }

    #[test]
    fn dual_axis_split_keeps_sign_and_count() {
        // dx=300,dy=-200 → 3 段，每段(100,-67)（按 max 轴定段数，符号保持）
        let segs = split_move(300, -200, 8);
        assert_eq!(segs, vec![(100, -67), (100, -67), (100, -67)]);
    }

    #[test]
    fn move_scale_changes_magnitude() {
        // cfg.move_scale=2.0 时 dx=10 → 20；=0.5 → 5
        let mut t = Translator::new(Config {
            move_scale: 2.0,
            ..Config::default()
        });
        let b = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 10, dy: 0 }));
        assert_eq!(hex_of(&b.frames[0]), hex_of(&mouse_move(0, 20, 0)));

        let mut t2 = Translator::new(Config {
            move_scale: 0.5,
            ..Config::default()
        });
        let b2 = t2.translate(InputEvent::Mouse(MouseEvent::Move { dx: 10, dy: 0 }));
        assert_eq!(hex_of(&b2.frames[0]), hex_of(&mouse_move(0, 5, 0)));
    }

    /// 阶段 8：运行时改 move_scale（托盘菜单调速度）—— 缩放仍由 scale_clamp 施加。
    #[test]
    fn set_move_scale_applies_at_runtime() {
        let mut t = Translator::new(Config::default());
        assert_eq!(t.move_scale(), 1.0);
        // 默认 1.0：dx=10 → 10
        let b0 = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 10, dy: 0 }));
        assert_eq!(hex_of(&b0.frames[0]), hex_of(&mouse_move(0, 10, 0)));

        // 运行时改为 2.0 → dx=10 → 20；改为 0.5 → 5（同一个 Translator 实例，无需重建）
        t.set_move_scale(2.0);
        assert_eq!(t.move_scale(), 2.0);
        let b1 = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 10, dy: 0 }));
        assert_eq!(hex_of(&b1.frames[0]), hex_of(&mouse_move(0, 20, 0)));

        t.set_move_scale(0.5);
        let b2 = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 10, dy: 0 }));
        assert_eq!(hex_of(&b2.frames[0]), hex_of(&mouse_move(0, 5, 0)));
    }

    #[test]
    fn segment_cap_respects_max_split_segments() {
        // max_split_segments=2 时 dx=1000 → 2 段(127,127)（钳位），不越界
        let mut t = Translator::new(Config {
            max_split_segments: 2,
            ..Config::default()
        });
        let b = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 1000, dy: 0 }));
        assert_eq!(b.len, 2);
        for e in b.iter() {
            // 每段 dx=127（被段数上限钳位；[4..6] 为 dx 小端）
            assert_eq!(&e.as_slice()[4..6], &[0x7F, 0x00]);
        }
        assert_eq!(t.stats().split_dropped, 0); // 未触发 MAX_MOVE 钳位
    }

    #[test]
    fn mouse_button_left_golden() {
        let mut t = Translator::new(Config::default());
        let down = t.translate(InputEvent::Mouse(MouseEvent::Button {
            button: MouseButton::Left,
            down: true,
        }));
        assert_eq!(down.len, 1);
        assert_eq!(hex_of(&down.frames[0]), "AA 04 02 01 01 AC");
        let up = t.translate(InputEvent::Mouse(MouseEvent::Button {
            button: MouseButton::Left,
            down: false,
        }));
        assert_eq!(up.len, 1);
        assert_eq!(hex_of(&up.frames[0]), "AA 04 02 01 00 AD");
    }

    #[test]
    fn mouse_button_right_middle_masks() {
        let mut t = Translator::new(Config::default());
        let r = t.translate(InputEvent::Mouse(MouseEvent::Button {
            button: MouseButton::Right,
            down: true,
        }));
        assert_eq!(hex_of(&r.frames[0]), hex_of(&mouse_btn(0x02, true)));
        let m = t.translate(InputEvent::Mouse(MouseEvent::Button {
            button: MouseButton::Middle,
            down: true,
        }));
        assert_eq!(hex_of(&m.frames[0]), hex_of(&mouse_btn(0x04, true)));
    }

    #[test]
    fn mouse_x1_x2_unsupported_no_frame() {
        // X1/X2 → Unsupported，0 帧 + dropped_unsupported += 1
        for btn in [MouseButton::X1, MouseButton::X2] {
            let mut t = Translator::new(Config::default());
            let b = t.translate(InputEvent::Mouse(MouseEvent::Button {
                button: btn,
                down: true,
            }));
            assert_eq!(b.len, 0);
            assert_eq!(t.stats().dropped_unsupported, 1);
        }
    }

    #[test]
    fn wheel_notch_conversion_and_golden() {
        let mut t = Translator::new(Config::default());
        let cases: [(i32, i8); 6] = [
            (120, 1),
            (-120, -1),
            (480, 4),
            (12000, 100),
            (-12000, -100),
            (60, 0), // 半格 → 0 帧
        ];
        for (delta, notch) in cases {
            let mut tt = Translator::new(Config::default());
            let b = tt.translate(InputEvent::Mouse(MouseEvent::Wheel { delta }));
            if notch == 0 {
                assert_eq!(b.len, 0, "delta={} 应不产帧", delta);
            } else {
                assert_eq!(b.len, 1, "delta={}", delta);
                assert_eq!(hex_of(&b.frames[0]), hex_of(&wheel(notch)));
            }
        }
        // 单独固化 +1 的 golden
        let b = t.translate(InputEvent::Mouse(MouseEvent::Wheel { delta: 120 }));
        assert_eq!(hex_of(&b.frames[0]), "AA 05 01 01 AF");
    }

    #[test]
    fn wheel_clamp_no_panic_no_wrap() {
        // delta=100000 → notch=833 → 钳到 127；-100000 → -127（不 panic、不回绕）
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Mouse(MouseEvent::Wheel { delta: 100_000 }));
        assert_eq!(b.len, 1);
        assert_eq!(hex_of(&b.frames[0]), hex_of(&wheel(127)));
        let b2 = t.translate(InputEvent::Mouse(MouseEvent::Wheel { delta: -100_000 }));
        assert_eq!(hex_of(&b2.frames[0]), hex_of(&wheel(-127)));
    }

    #[test]
    fn wheel_h_accumulates_sub_120_deltas() {
        // 触控板典型：连续 <120 的小 delta 跨事件累积，每满 120 才产 1 格、余数保留。
        // 60 + 60 = 120 → 第 2 次触发 1 格(+1)，acc 归 0；再 60 不触发，再 60 触发。
        let mut t = Translator::new(Config::default());
        let b1 = t.translate(InputEvent::Mouse(MouseEvent::WheelH { delta: 60 }));
        assert_eq!(b1.len, 0, "累积未满 120 不应产帧 (acc=60)");
        let b2 = t.translate(InputEvent::Mouse(MouseEvent::WheelH { delta: 60 }));
        assert_eq!(b2.len, 1, "累积到 120 应产 1 格 (acc=120)");
        assert_eq!(hex_of(&b2.frames[0]), hex_of(&wheel_h(1)));
        let b3 = t.translate(InputEvent::Mouse(MouseEvent::WheelH { delta: 60 }));
        assert_eq!(b3.len, 0, "余数 60 未满 120 不应产帧 (acc=60)");
        let b4 = t.translate(InputEvent::Mouse(MouseEvent::WheelH { delta: 60 }));
        assert_eq!(b4.len, 1, "再累积到 120 应再产 1 格 (acc=120)");
        assert_eq!(hex_of(&b4.frames[0]), hex_of(&wheel_h(1)));

        // 负向累积：-240 → -2 格
        let mut t2 = Translator::new(Config::default());
        let b2n = t2.translate(InputEvent::Mouse(MouseEvent::WheelH { delta: -240 }));
        assert_eq!(b2n.len, 1);
        assert_eq!(hex_of(&b2n.frames[0]), hex_of(&wheel_h(-2)));
    }

    #[test]
    fn drag_sequence_move_buttons_field_always_zero() {
        // Left down → Move(20,0)×3 → Left up → 5 帧，MOVE 帧 buttons 恒 0x00
        let mut t = Translator::new(Config::default());
        let mut all_frames: Vec<Encoded> = Vec::new();
        all_frames.extend(
            t.translate(InputEvent::Mouse(MouseEvent::Button {
                button: MouseButton::Left,
                down: true,
            }))
            .iter()
            .cloned(),
        );
        for _ in 0..3 {
            all_frames.extend(
                t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 20, dy: 0 }))
                    .iter()
                    .cloned(),
            );
        }
        all_frames.extend(
            t.translate(InputEvent::Mouse(MouseEvent::Button {
                button: MouseButton::Left,
                down: false,
            }))
            .iter()
            .cloned(),
        );
        assert_eq!(all_frames.len(), 5);
        // 第 2/3/4 帧是 MOVE（CMD=0x03），buttons 字段（payload[0] = as_slice()[3]）必须为 0
        for f in &all_frames[1..4] {
            assert_eq!(f.as_slice()[1], 0x03); // CMD_MOUSE_MOVE
            assert_eq!(f.as_slice()[3], 0x00); // buttons 字段
        }
        assert_eq!(t.stats().split_segments, 3); // sanity：3 次 move 各 1 段
    }

    #[test]
    fn big_move_respects_batch_capacity_no_panic() {
        // 单次 dx=5000 → 8 段 = 恰好 MAX_FRAMES_PER_EVENT，不越界、不 panic
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 5000, dy: 0 }));
        assert_eq!(b.len, MAX_FRAMES_PER_EVENT);
        assert!(b.len <= MAX_FRAMES_PER_EVENT);
    }

    // ===================== 4.5 消费键（默认关闭） =====================

    use serial_protocol::consumer;

    #[test]
    fn consumer_media_keys_mapped_in_keys() {
        // 7 个媒体键 usage golden（经 map_vk）
        assert_eq!(map_vk(vk::VK_MEDIA_PLAY_PAUSE, false), KeyAction::Consumer(0x00CD));
        assert_eq!(map_vk(vk::VK_MEDIA_STOP, false), KeyAction::Consumer(0x00B7));
        assert_eq!(map_vk(vk::VK_MEDIA_PREV_TRACK, false), KeyAction::Consumer(0x00B6));
        assert_eq!(map_vk(vk::VK_MEDIA_NEXT_TRACK, false), KeyAction::Consumer(0x00B5));
        assert_eq!(map_vk(vk::VK_VOLUME_MUTE, false), KeyAction::Consumer(0x00E2));
        assert_eq!(map_vk(vk::VK_VOLUME_DOWN, false), KeyAction::Consumer(0x00EA));
        assert_eq!(map_vk(vk::VK_VOLUME_UP, false), KeyAction::Consumer(0x00E9));
    }

    #[test]
    fn consumer_disabled_by_default_produces_no_frame() {
        // enable_consumer 默认 false → 媒体键 0 帧 + dropped_consumer==1
        let mut t = Translator::new(Config::default());
        let b = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_VOLUME_UP,
            extended: false,
        }));
        assert_eq!(b.len, 0);
        assert_eq!(t.stats().dropped_consumer, 1);
        // dropped_unsupported 不应被污染
        assert_eq!(t.stats().dropped_unsupported, 0);
    }

    #[test]
    fn consumer_enabled_produces_play_pause_golden() {
        // enable_consumer=true → Play/Pause 产 1 帧 AA 06 02 CD 00 63（phase3 附 1 golden）
        let mut t = Translator::new(Config {
            enable_consumer: true,
            ..Config::default()
        });
        let b = t.translate(InputEvent::Key(KeyEvent::Down {
            vk: vk::VK_MEDIA_PLAY_PAUSE,
            extended: false,
        }));
        assert_eq!(b.len, 1);
        assert_eq!(hex_of(&b.frames[0]), "AA 06 02 CD 00 63");
        assert_eq!(hex_of(&b.frames[0]), hex_of(&consumer(0x00CD)));
        assert_eq!(t.stats().dropped_consumer, 0);
    }

    #[test]
    fn consumer_up_event_produces_no_frame() {
        // 按下即触发语义：Up 事件不产帧（无论 enable_consumer）
        let mut t = Translator::new(Config {
            enable_consumer: true,
            ..Config::default()
        });
        let b = t.translate(InputEvent::Key(KeyEvent::Up {
            vk: vk::VK_MEDIA_PLAY_PAUSE,
            extended: false,
        }));
        assert_eq!(b.len, 0);
    }

    #[test]
    fn consumer_usage_encoded_little_endian() {
        // consumer(0x00CD) payload 小端 [0xCD, 0x00]；consumer(0xFFFF) [0xFF, 0xFF]
        let e = consumer(0x00CD);
        assert_eq!(&e.as_slice()[3..5], &[0xCD, 0x00]);
        assert_eq!(e.as_slice()[2], 0x02); // LEN = 2
        let f = consumer(0xFFFF);
        assert_eq!(&f.as_slice()[3..5], &[0xFF, 0xFF]);
    }
}
