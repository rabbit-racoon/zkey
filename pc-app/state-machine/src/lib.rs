//! # state-machine —— 捕获状态机（输入事件/链路事件 → 状态迁移 → 纯意图 Effect）
//!
//! 纯逻辑 crate，**零 Windows 依赖**（plan §5.1 硬要求）：事件与状态全用纯数据枚举
//! 表达。Linux/macOS 也能 `cargo test`，CI 友好。
//!
//! ## 依赖方向（务必遵守）
//!
//! ```text
//! serial-protocol        （零依赖，协议单一事实来源）
//!       ▲
//!       │
//! state-machine          ← 只依赖 serial-protocol；绝不依赖 hid-translator
//!       ▲
//!       │
//!   pc-remote（阶段 7）
//! ```
//!
//! 本 crate **只产出 `Effect` 意图、不执行任何动作**（不写串口、不装钩子、不动托盘）：
//! 执行由阶段 7 的 `pc-remote` 编排层兑现。`state-machine` 与 `hid-translator` 正交——
//! 前者管「此刻该不该捕获」，后者管「一次输入产生哪些帧」，二者互不依赖。
//!
//! ## 状态 / 事件 / 意图 契约
//!
//! - **`State`**：`Disconnected` / `ConnectedIdle` / `Capturing` / `Released` 四态。
//! - **`Event`**：USB 链路事件 + 热键（Capture/Release）+ `BleLink`（由 PONG status 解析，
//!   阶段 5）。`HeartbeatTimeout`（PING 无 PONG）语义等价于 `UsbDisconnected`。
//! - **`Effect`**：`EnableHooks` / `DisableHooks` / `SendReleaseAll` / `ResetTranslator` /
//!   `UpdateTray` / `StartHeartbeat` / `StopHeartbeat` —— 都是「让编排层去做」的纯意图。
//! - **关键不变量**：**BLE 连接是独立字段、不参与主状态迁移**（见 `Event::BleLink`）。
//!   这保证「Capturing → Released 释放后，BLE 链接保持；再按 K 重新 Capture 时无需重配对」
//!   （这是 plan §2 的两条验收项之一，落成独立用例 `released_keeps_ble_link` /
//!   `re_capture_needs_no_repairing`，见 4.7）。
//! - `Effects` 固定 `4` 个槽位：**实测「Capturing → Released」一次恰好产出
//!   `DisableHooks / SendReleaseAll / ResetTranslator / UpdateTray` 四个**，少于 4 会溢出。
//!
//! ## 与后续步骤的关系
//!
//! - 4.6 `Machine` 定义（四态迁移表 + `handle()`）
//! - 4.7 迁移矩阵全覆盖单测（含两条 ⭐ 验收项）
//! - 4.8 与 `hid-translator` 联合会话级测试

#![forbid(unsafe_code)]

/// 主状态（不含 BLE 连接；BLE 是独立字段，见 `Event::BleLink`）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Disconnected,
    ConnectedIdle,
    Capturing,
    Released,
}

/// 触发迁移的事件。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// serial-com 枚举并打开 COM 成功
    UsbConnected,
    /// 拔线 / 打开失败
    UsbDisconnected,
    /// PING 无 PONG（阶段 5）：语义等价于 UsbDisconnected
    HeartbeatTimeout,
    /// 热键 Ctrl+Alt+Shift+K
    Capture,
    /// 热键 Ctrl+Alt+Shift+Q（钩子内识别，plan §3.4）
    Release,
    /// 由 PONG status 解析的 BLE 链路状态（阶段 5）；独立字段，不参与主迁移
    BleLink { connected: bool, encrypted: bool },
}

/// 状态机产出的纯意图（`pc-remote` 阶段 7 兑现）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    EnableHooks,
    DisableHooks,
    SendReleaseAll,
    ResetTranslator,
    UpdateTray(TrayState),
    StartHeartbeat,
    StopHeartbeat,
}

/// 托盘状态（连同 `Effect::UpdateTray` 告知编排层刷新 UI）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrayState {
    Disconnected,
    ConnectedIdle,
    Capturing,
    Released,
}

/// 一次 `handle()` 产出的 Effect 批次。固定 4 槽（Capturing→Released 恰好 4 个），不溢出。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Effects {
    items: [Effect; 4],
    len: usize,
}

/// `Effects::push` 满槽时返回。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EffectsFull;

impl Effects {
    pub const fn new() -> Self {
        Effects {
            items: [Effect::StopHeartbeat; 4],
            len: 0,
        }
    }

    pub fn push(&mut self, e: Effect) -> Result<(), EffectsFull> {
        if self.len >= 4 {
            return Err(EffectsFull);
        }
        self.items[self.len] = e;
        self.len += 1;
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Effect> {
        self.items[..self.len].iter()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for Effects {
    fn default() -> Self {
        Self::new()
    }
}

// ---- 状态机 ----

/// BLE 链路状态（**独立字段**，不参与主状态迁移，见 `Event::BleLink` 与下方不变量）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BleLink {
    pub connected: bool,
    pub encrypted: bool,
}

/// 捕获状态机：输入事件 / 链路事件 → 主状态迁移 → 纯意图 `Effect` 批次。
///
/// ⚠️ 关键不变量（plan §5.2 / phase4 §4.6）：
/// 1. **BLE 连接是独立字段（`ble`），不参与主状态迁移**。`Event::BleLink` 只更新
///    `ble` 字段、**绝不改 `state`**——这保证「Capturing → Released 释放后 BLE 仍保持；
///    再按 K 重新 Capture 无需重配对」（见 4.7 两条 ⭐ 验收用例）。
/// 2. `UsbConnected` 只从 `Disconnected` 生效；其它状态下重复上报 = 幂等，无副作用。
/// 3. `UsbDisconnected` / `HeartbeatTimeout` 从**任何**状态回到 `Disconnected`。
/// 4. 仅 `Capturing` 状态下输入事件应被钩子转发——`is_capturing()` 是阶段 7 判断
///    「要不要发帧」的唯一依据。
pub struct Machine {
    state: State,
    ble: BleLink,
}

impl Machine {
    /// 初始状态 `Disconnected`，BLE 链路未连接。
    pub const fn new() -> Self {
        Machine {
            state: State::Disconnected,
            ble: BleLink {
                connected: false,
                encrypted: false,
            },
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn ble(&self) -> BleLink {
        self.ble
    }

    /// 是否正在捕获（阶段 7 钩子据此决定是否转发输入）。
    pub fn is_capturing(&self) -> bool {
        self.state == State::Capturing
    }

    /// 处理一个事件，返回本次应兑现的 `Effect` 意图批次（固定 4 槽，绝不溢出）。
    ///
    /// 所有迁移逻辑集中在此，作为「迁移表」的唯一事实来源；4.7 的矩阵单测逐格覆盖。
    pub fn handle(&mut self, e: Event) -> Effects {
        let mut fx = Effects::new();
        match e {
            // ---------- USB 链路 ----------
            Event::UsbConnected => {
                // 仅从 Disconnected 生效；已连接态重复上报 = 幂等，无副作用
                if self.state == State::Disconnected {
                    self.state = State::ConnectedIdle;
                    let _ = fx.push(Effect::StartHeartbeat);
                    let _ = fx.push(Effect::UpdateTray(TrayState::ConnectedIdle));
                }
            }
            // 拔线 / 心跳超时：从任何态回 Disconnected（语义等价）
            Event::UsbDisconnected | Event::HeartbeatTimeout => {
                // 已断开时再收到断开/超时 = 幂等无副作用：心跳本就未运行、无需 Stop，
                // 也不应再刷一次托盘（避免阶段 7 把「无变化」误当「状态变化」处理）。
                // 这是 4.7 对迁移矩阵 `Disconnected` 行「不变」语义的精确落地。
                if self.state == State::Disconnected {
                    return fx; // fx 为空
                }
                let was_capturing = self.state == State::Capturing;
                self.state = State::Disconnected;
                // 断开时 COM 已不可达，不再发 SendReleaseAll（设备自行感知断连）；
                // 仅 DisableHooks + ResetTranslator 清理本地状态，避免 4 槽溢出。
                if was_capturing {
                    let _ = fx.push(Effect::DisableHooks);
                    let _ = fx.push(Effect::ResetTranslator);
                }
                let _ = fx.push(Effect::StopHeartbeat);
                let _ = fx.push(Effect::UpdateTray(TrayState::Disconnected));
            }

            // ---------- 热键 ----------
            Event::Capture => {
                // 无 USB 不能捕获
                if self.state == State::Disconnected {
                    return fx;
                }
                // 仅在非 Capturing 时进入 Capturing（已在 Capturing = 幂等）
                if self.state != State::Capturing {
                    self.state = State::Capturing;
                    let _ = fx.push(Effect::EnableHooks);
                    let _ = fx.push(Effect::UpdateTray(TrayState::Capturing));
                }
            }
            Event::Release => {
                // 仅 Capturing 可释放（⭐ 恰好 4 个 effect：DisableHooks / SendReleaseAll /
                // ResetTranslator / UpdateTray）。其它态 = 幂等，无副作用。
                if self.state == State::Capturing {
                    self.state = State::Released;
                    let _ = fx.push(Effect::DisableHooks);
                    let _ = fx.push(Effect::SendReleaseAll);
                    let _ = fx.push(Effect::ResetTranslator);
                    let _ = fx.push(Effect::UpdateTray(TrayState::Released));
                }
            }

            // ---------- BLE 链路（独立字段，不改 state）----------
            Event::BleLink { connected, encrypted } => {
                // 只更新链路字段；主状态不变（核心不变量）。
                // 4.7 补充：Capturing 下发生「断→连」跃迁时，对端可能残留按键状态，
                // 补发 `SendReleaseAll` + `ResetTranslator` 清对端+本地（与 Release 同因，
                // 但此处由链路恢复触发，而非热键）。非 Capturing 或非跃迁则仅更新字段、无 effect。
                let was_connected = self.ble.connected;
                self.ble = BleLink { connected, encrypted };
                if self.state == State::Capturing && !was_connected && connected {
                    let _ = fx.push(Effect::SendReleaseAll);
                    let _ = fx.push(Effect::ResetTranslator);
                }
            }
        }
        fx
    }
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_push_until_full() {
        let mut e = Effects::new();
        for _ in 0..4 {
            assert!(e.push(Effect::StopHeartbeat).is_ok());
        }
        assert_eq!(e.iter().count(), 4);
        assert!(e.push(Effect::StopHeartbeat).is_err());
    }

    #[test]
    fn effects_default_is_empty() {
        assert!(Effects::new().is_empty());
    }

    // ===================== 4.6 Machine 基本不变量 =====================

    #[test]
    fn machine_new_starts_disconnected() {
        let m = Machine::new();
        assert_eq!(m.state(), State::Disconnected);
        assert!(!m.is_capturing());
        assert!(!m.ble().connected);
        assert!(!m.ble().encrypted);
    }

    #[test]
    fn capture_without_usb_is_ignored() {
        // 无 USB 时 Capture 无效：仍是 Disconnected、无 effect
        let mut m = Machine::new();
        let fx = m.handle(Event::Capture);
        assert_eq!(m.state(), State::Disconnected);
        assert!(!m.is_capturing());
        assert!(fx.is_empty());
    }

    #[test]
    fn ble_link_does_not_change_main_state() {
        // BleLink 只更新 ble 字段，绝不改 state（核心不变量）
        let mut m = Machine::new();
        m.handle(Event::UsbConnected); // -> ConnectedIdle
        m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        assert_eq!(m.state(), State::ConnectedIdle); // 不变
        assert!(m.ble().connected);
        assert!(m.ble().encrypted);
        // 再次收到未连接事件，state 仍不变
        m.handle(Event::BleLink {
            connected: false,
            encrypted: false,
        });
        assert_eq!(m.state(), State::ConnectedIdle);
        assert!(!m.ble().connected);
    }

    #[test]
    fn usb_reconnect_is_idempotent() {
        // Disconnected -> ConnectedIdle 后重复 UsbConnected 无副作用
        let mut m = Machine::new();
        let _ = m.handle(Event::UsbConnected);
        let fx = m.handle(Event::UsbConnected);
        assert_eq!(m.state(), State::ConnectedIdle);
        assert!(fx.is_empty());
    }

    #[test]
    fn effects_capacity_four_holds_capturing_to_released() {
        // Capturing -> Released 恰好 4 个 effect，不溢出（4.1 风险固化）
        let mut m = Machine::new();
        m.handle(Event::UsbConnected);
        m.handle(Event::Capture);
        let fx = m.handle(Event::Release);
        assert_eq!(fx.iter().count(), 4);
        let kinds: Vec<Effect> = fx.iter().copied().collect();
        assert!(kinds.contains(&Effect::DisableHooks));
        assert!(kinds.contains(&Effect::SendReleaseAll));
        assert!(kinds.contains(&Effect::ResetTranslator));
        assert!(kinds.contains(&Effect::UpdateTray(TrayState::Released)));
    }

    // ===================== 4.7 迁移矩阵逐格单测 =====================
    //
    // 4×6 矩阵（附 3 有完整版）逐格断言：每行 4 态 × 每列 5 类事件 = 20 格。
    // 列 `UsbDisconnected/HeartbeatTimeout` 在矩阵里合并为一列（语义等价），
    // 其「两事件效应完全相同」由 `heartbeat_timeout_equals_usb_disconnected` 单独钉死。
    // 起始态用 `machine_in` 驱动到，不触碰 BleLink（保持默认未连接），除非测试显式设置。

    /// 把机器驱动到给定起始主状态（不影响 BleLink 字段，保持默认未连接）。
    fn machine_in(state: State) -> Machine {
        let mut m = Machine::new();
        match state {
            State::Disconnected => {}
            State::ConnectedIdle => {
                m.handle(Event::UsbConnected);
            }
            State::Capturing => {
                m.handle(Event::UsbConnected);
                m.handle(Event::Capture);
            }
            State::Released => {
                m.handle(Event::UsbConnected);
                m.handle(Event::Capture);
                m.handle(Event::Release);
            }
        }
        m
    }

    /// 把 `Effects` 转成可比较的 `Vec`。
    fn fx_vec(fx: &Effects) -> Vec<Effect> {
        fx.iter().copied().collect()
    }

    /// 断言「起始态 + 事件」得到期望终态与期望 effect 序列（矩阵单元主断言）。
    fn assert_cell(state_before: State, ev: Event, expect_state: State, expect_fx: &[Effect]) {
        let mut m = machine_in(state_before);
        let fx = m.handle(ev);
        assert_eq!(
            m.state(),
            expect_state,
            "state mismatch for {:?}+{:?}",
            state_before,
            ev
        );
        assert_eq!(
            fx_vec(&fx),
            expect_fx,
            "effects mismatch for {:?}+{:?}",
            state_before,
            ev
        );
    }

    // ---- Disconnected 行（列：UsbConnected / UsbDisconnected / Capture / Release / BleLink）----
    #[test]
    fn cell_disc_usb_connected() {
        assert_cell(
            State::Disconnected,
            Event::UsbConnected,
            State::ConnectedIdle,
            &[
                Effect::StartHeartbeat,
                Effect::UpdateTray(TrayState::ConnectedIdle),
            ],
        );
    }
    #[test]
    fn cell_disc_usb_disconnected() {
        // 已断开再收到断开 = 幂等无副作用（4.7 对 4.6 的 refinement，矩阵「不变」语义）
        assert_cell(State::Disconnected, Event::UsbDisconnected, State::Disconnected, &[]);
    }
    #[test]
    fn cell_disc_capture() {
        // 无 USB 不能捕获
        assert_cell(State::Disconnected, Event::Capture, State::Disconnected, &[]);
    }
    #[test]
    fn cell_disc_release() {
        assert_cell(State::Disconnected, Event::Release, State::Disconnected, &[]);
    }
    #[test]
    fn cell_disc_ble_link() {
        let mut m = machine_in(State::Disconnected);
        let fx = m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        assert_eq!(m.state(), State::Disconnected);
        assert!(m.ble().connected && m.ble().encrypted);
        assert!(fx.is_empty());
    }

    // ---- ConnectedIdle 行 ----
    #[test]
    fn cell_idle_usb_connected() {
        assert_cell(State::ConnectedIdle, Event::UsbConnected, State::ConnectedIdle, &[]);
    }
    #[test]
    fn cell_idle_usb_disconnected() {
        assert_cell(
            State::ConnectedIdle,
            Event::UsbDisconnected,
            State::Disconnected,
            &[
                Effect::StopHeartbeat,
                Effect::UpdateTray(TrayState::Disconnected),
            ],
        );
    }
    #[test]
    fn cell_idle_capture() {
        assert_cell(
            State::ConnectedIdle,
            Event::Capture,
            State::Capturing,
            &[Effect::EnableHooks, Effect::UpdateTray(TrayState::Capturing)],
        );
    }
    #[test]
    fn cell_idle_release() {
        // 未捕获下 Release 无效（幂等）
        assert_cell(State::ConnectedIdle, Event::Release, State::ConnectedIdle, &[]);
    }
    #[test]
    fn cell_idle_ble_link() {
        let mut m = machine_in(State::ConnectedIdle);
        let fx = m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        assert_eq!(m.state(), State::ConnectedIdle);
        assert!(fx.is_empty());
    }

    // ---- Capturing 行 ----
    #[test]
    fn cell_cap_usb_connected() {
        assert_cell(State::Capturing, Event::UsbConnected, State::Capturing, &[]);
    }
    #[test]
    fn cell_cap_usb_disconnected() {
        // 拔线：从 Capturing 离开，4 个 effect（含本地 ResetTranslator），不发 SendReleaseAll
        assert_cell(
            State::Capturing,
            Event::UsbDisconnected,
            State::Disconnected,
            &[
                Effect::DisableHooks,
                Effect::ResetTranslator,
                Effect::StopHeartbeat,
                Effect::UpdateTray(TrayState::Disconnected),
            ],
        );
    }
    #[test]
    fn cell_cap_capture() {
        // 已在捕获，再 Capture = 幂等
        assert_cell(State::Capturing, Event::Capture, State::Capturing, &[]);
    }
    #[test]
    fn cell_cap_release() {
        // 恰好 4 个 effect，占满 Effects 容量
        assert_cell(
            State::Capturing,
            Event::Release,
            State::Released,
            &[
                Effect::DisableHooks,
                Effect::SendReleaseAll,
                Effect::ResetTranslator,
                Effect::UpdateTray(TrayState::Released),
            ],
        );
    }
    #[test]
    fn cell_cap_ble_link() {
        // Capturing + BLE 已连，再收 BleLink{true} = 无跃迁，仅更新字段、无 effect
        let mut m = machine_in(State::Capturing);
        m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        let fx = m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        assert_eq!(m.state(), State::Capturing);
        assert!(m.ble().connected && m.ble().encrypted);
        assert!(fx.is_empty());
    }

    // ---- Released 行 ----
    #[test]
    fn cell_rel_usb_connected() {
        assert_cell(State::Released, Event::UsbConnected, State::Released, &[]);
    }
    #[test]
    fn cell_rel_usb_disconnected() {
        // 从 Released 断连：非捕获态，2 个 effect（无 ResetTranslator）
        assert_cell(
            State::Released,
            Event::UsbDisconnected,
            State::Disconnected,
            &[
                Effect::StopHeartbeat,
                Effect::UpdateTray(TrayState::Disconnected),
            ],
        );
    }
    #[test]
    fn cell_rel_capture() {
        // 再按 K 重新捕获（⭐ 免重配对的可测证据，见下文独立用例）
        assert_cell(
            State::Released,
            Event::Capture,
            State::Capturing,
            &[Effect::EnableHooks, Effect::UpdateTray(TrayState::Capturing)],
        );
    }
    #[test]
    fn cell_rel_release() {
        // 已释放，再 Release = 幂等
        assert_cell(State::Released, Event::Release, State::Released, &[]);
    }
    #[test]
    fn cell_rel_ble_link() {
        let mut m = machine_in(State::Released);
        let fx = m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        assert_eq!(m.state(), State::Released);
        assert!(fx.is_empty());
    }

    // ===================== ⭐ plan §5.2 / 验收汇总表 两条验收项 =====================

    /// ⭐ **释放后 BLE 保持**：`Capturing → Release` 只改主状态，绝不触碰 BleLink 字段。
    ///
    /// 架构层面承诺：「释放后 BLE 链接保持」在逻辑层的可测表述就是
    /// （a）`Release` 的 effect 集合全是主状态相关意图，没有任何「断开 BLE」的变体
    /// （`Effect` 枚举本就没有此类变体，固化于此，后人若新增断 BLE 变体会立刻破坏本断言）；
    /// （b）`ble()` 字段在 Release 前后完全一致。
    #[test]
    fn released_keeps_ble_link() {
        let mut m = Machine::new();
        m.handle(Event::UsbConnected);
        m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        m.handle(Event::Capture); // -> Capturing，ble 已连
        let fx = m.handle(Event::Release); // -> Released
        assert_eq!(m.state(), State::Released);
        // 关键断言：ble 字段保持连接（这是「释放后无需重配对」的前提）
        assert_eq!(m.ble(), BleLink { connected: true, encrypted: true });
        // 关键断言：Release 的 4 个 effect 全是主状态相关，无 BLE 链路操作
        assert_eq!(
            fx_vec(&fx),
            vec![
                Effect::DisableHooks,
                Effect::SendReleaseAll,
                Effect::ResetTranslator,
                Effect::UpdateTray(TrayState::Released),
            ]
        );
    }

    /// ⭐ **再 K 免重配对**：承接上条，`Released → Capture` 的 effects 恰好
    /// `[EnableHooks, UpdateTray(Capturing)]`——**不含** `SendReleaseAll`、
    /// **不含**任何重连/配对类意图（本 crate 根本没有此类变体）。
    ///
    /// 这是「免重配对」在逻辑层唯一能断言的证据：如果重新捕获需要重配对，那 effect 里
    /// 必然要带一个「重连/配对」意图；而这里一个都没有，且 `ble()` 字段从头到尾未被清空。
    #[test]
    fn re_capture_needs_no_repairing() {
        let mut m = Machine::new();
        m.handle(Event::UsbConnected);
        m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        m.handle(Event::Capture);
        m.handle(Event::Release); // -> Released，ble 仍连
        let fx = m.handle(Event::Capture); // 再按 K
        assert_eq!(m.state(), State::Capturing);
        // ble 保持（未被清空）——「无需重配对」的直接证据
        assert_eq!(m.ble(), BleLink { connected: true, encrypted: true });
        // 再捕获的 effect 恰好两个主状态意图
        let v = fx_vec(&fx);
        assert_eq!(
            v,
            vec![Effect::EnableHooks, Effect::UpdateTray(TrayState::Capturing)]
        );
        // 显式断言：没有「重发 RELEASE_ALL」、没有任何断/连 BLE / 心跳类意图
        assert!(!v.contains(&Effect::SendReleaseAll));
        assert!(!v.contains(&Effect::StopHeartbeat));
        assert!(!v.contains(&Effect::StartHeartbeat));
    }

    // ===================== 其余规格表用例 =====================

    /// ⭐ **Q 在屏蔽中可达**：Capturing 下连续 Release ×3，第一次生效、后两次幂等空 effects。
    /// 对应 plan §3.4「Q 必须在屏蔽中可达」——屏蔽（Capturing）期间 Q 仍能被识别并释放。
    #[test]
    fn release_repeatable_while_capturing() {
        let mut m = Machine::new();
        m.handle(Event::UsbConnected);
        m.handle(Event::Capture);
        let f1 = m.handle(Event::Release);
        assert_eq!(m.state(), State::Released);
        assert_eq!(f1.iter().count(), 4); // 第一次生效
        let f2 = m.handle(Event::Release);
        let f3 = m.handle(Event::Release);
        assert_eq!(m.state(), State::Released); // 后两次状态不变
        assert!(f2.is_empty()); // 幂等
        assert!(f3.is_empty());
    }

    /// ⭐ **USB 断连触发清状态**：Capturing 下 UsbDisconnected 回 Disconnected 且含 ResetTranslator，
    /// 防再接管时丢键（本地 translator 必须清，否则残留按下键 → 再捕获后误发 up）。
    #[test]
    fn usb_disconnect_clears_capturing_state() {
        let mut m = Machine::new();
        m.handle(Event::UsbConnected);
        m.handle(Event::Capture);
        let fx = m.handle(Event::UsbDisconnected);
        assert_eq!(m.state(), State::Disconnected);
        let v = fx_vec(&fx);
        assert!(v.contains(&Effect::ResetTranslator));
        assert!(v.contains(&Effect::DisableHooks));
        // 注意：USB 已断，COM 不可达 → 不发 SendReleaseAll（与 Released 路径不同）
        assert!(!v.contains(&Effect::SendReleaseAll));
    }

    /// BLE 独立性：任意状态下发 BleLink{false} / BleLink{true} 都**不变主状态**，
    /// 且 ble 字段按事件更新；容量不溢出。
    #[test]
    fn ble_link_never_changes_main_state() {
        for s in [
            State::Disconnected,
            State::ConnectedIdle,
            State::Capturing,
            State::Released,
        ] {
            for ev in [
                Event::BleLink {
                    connected: false,
                    encrypted: false,
                },
                Event::BleLink {
                    connected: true,
                    encrypted: true,
                },
            ] {
                let before = s;
                let mut m = machine_in(s);
                let fx = m.handle(ev);
                assert_eq!(m.state(), before, "BleLink 不应改主状态 {:?}+{:?}", s, ev);
                let b = match ev {
                    Event::BleLink { connected, encrypted } => BleLink { connected, encrypted },
                    _ => unreachable!(),
                };
                assert_eq!(m.ble(), b);
                assert!(fx.iter().count() <= 4);
            }
        }
    }

    /// BLE 断→连补发：Capturing 下 BLE 先断再连 → 补发 `SendReleaseAll` + `ResetTranslator`
    /// （清对端可能残留的按键状态），主状态保持 Capturing（独立字段语义）。
    #[test]
    fn capturing_ble_reconnect_reissues_release_all() {
        let mut m = machine_in(State::Capturing);
        let off = m.handle(Event::BleLink {
            connected: false,
            encrypted: false,
        });
        assert!(off.is_empty());
        assert_eq!(m.state(), State::Capturing);
        let fx = m.handle(Event::BleLink {
            connected: true,
            encrypted: true,
        });
        assert_eq!(m.state(), State::Capturing); // 主状态不变
        assert_eq!(
            fx_vec(&fx),
            vec![Effect::SendReleaseAll, Effect::ResetTranslator]
        );
    }

    /// 心跳超时与 USB 断连等价：每个起始态下两事件 effect 完全相同、终态相同。
    #[test]
    fn heartbeat_timeout_equals_usb_disconnected() {
        for s in [
            State::Disconnected,
            State::ConnectedIdle,
            State::Capturing,
            State::Released,
        ] {
            let mut m1 = machine_in(s);
            let mut m2 = machine_in(s);
            let f1 = m1.handle(Event::UsbDisconnected);
            let f2 = m2.handle(Event::HeartbeatTimeout);
            assert_eq!(m1.state(), m2.state(), "终态应一致 at {:?}", s);
            assert_eq!(fx_vec(&f1), fx_vec(&f2), "effects 应一致 at {:?}", s);
        }
    }

    /// 初始态：`Machine::new()` → `Disconnected`、`is_capturing()==false`、ble 全 false。
    #[test]
    fn initial_state_is_disconnected_and_not_capturing() {
        let m = Machine::new();
        assert_eq!(m.state(), State::Disconnected);
        assert!(!m.is_capturing());
        assert_eq!(
            m.ble(),
            BleLink {
                connected: false,
                encrypted: false
            }
        );
    }

    /// Effects 不溢出：任何「起始态 × 事件」组合的 effect 数恒 ≤ 4（容量边界固化）。
    #[test]
    fn effects_never_exceeds_capacity() {
        for s in [
            State::Disconnected,
            State::ConnectedIdle,
            State::Capturing,
            State::Released,
        ] {
            for ev in [
                Event::UsbConnected,
                Event::UsbDisconnected,
                Event::HeartbeatTimeout,
                Event::Capture,
                Event::Release,
                Event::BleLink {
                    connected: true,
                    encrypted: true,
                },
            ] {
                let mut m = machine_in(s);
                let fx = m.handle(ev);
                assert!(fx.iter().count() <= 4, "溢出 at {:?}+{:?}", s, ev);
            }
        }
    }

    /// 全路径遍历：穷举 6 事件的长度-4 序列（≤ 6^4=1296 条，×4 起始态），
    /// 从不 panic，且 `state()` 恒为四态之一、effect 数恒 ≤ 4。
    #[test]
    fn all_event_sequences_never_panic_and_state_valid() {
        let events = [
            Event::UsbConnected,
            Event::UsbDisconnected,
            Event::HeartbeatTimeout,
            Event::Capture,
            Event::Release,
            Event::BleLink {
                connected: true,
                encrypted: true,
            },
        ];
        for &e0 in &events {
            for &e1 in &events {
                for &e2 in &events {
                    for &e3 in &events {
                        let mut m = Machine::new();
                        for e in [e0, e1, e2, e3] {
                            let fx = m.handle(e);
                            assert!(fx.iter().count() <= 4);
                            match m.state() {
                                State::Disconnected
                                | State::ConnectedIdle
                                | State::Capturing
                                | State::Released => {}
                            }
                        }
                    }
                }
            }
        }
    }
}
