//! 心跳看门狗（阶段 5.4）—— **纯函数**，注入 `now: u64`。
//!
//! 心跳 = 周期性发 PING、期望在超时窗口内收到 PONG。本模块只做**计时纯逻辑**：
//! 「PONG 来了就续命；超过 `timeout_ms` 没来就报一次超时」。把「发 PING」这个副作用
//! 留给编排层 / 线程循环（5.6 / 阶段 7），保持本步确定性可测。
//!
//! 这步兑现 衔接备忘「PING 无回应 → `Event::HeartbeatTimeout`」：`tick()` 返回 `Some(())`
//! 时，编排层（阶段 7）据此发 `state_machine::Event::HeartbeatTimeout`（见 [`Heartbeat::to_event`]）。
//!
//! **红线（见 `docs/phase5.md` 附 2）**：本模块全部接收 `now: u64`，**不调用 `Instant::now()`**，
//! 保证单测确定性；不依赖 `windows`，只用 `state_machine` 的数据枚举。

use state_machine::Event;

/// 心跳看门狗。所有时间用 `u64` 毫秒参数注入，无任何时间源依赖。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Heartbeat {
    /// 发 PING 的周期（编排层用，本步不主动发）。
    interval_ms: u64,
    /// 距上次 PONG 超过此值即判定超时（必须 > interval_ms，防御性由 `with_defaults` / 单测保证）。
    timeout_ms: u64,
    /// 最近一次 PONG 的时刻（now 注入）。
    last_pong_ms: u64,
    /// 是否已建立连接、开始计心跳。
    armed: bool,
    /// 本轮超时是否已上报（避免 `tick` 每毫秒重复报）。
    flagged: bool,
}

impl Heartbeat {
    /// 建议默认：发 PING 周期 2000ms，超时窗口 4000ms（≈ 2 个周期没回 PONG 才判死，
    /// 容忍偶发丢 PONG）。具体手感阶段 7 调。
    pub const DEFAULT_INTERVAL_MS: u64 = 2000;
    /// 建议默认超时窗口 = 2× 周期。
    pub const DEFAULT_TIMEOUT_MS: u64 = 4000;

    /// 用自定义间隔/超时构造（纯数据，无副作用）。
    ///
    /// ⚠️ 契约要求 `timeout_ms > interval_ms`（防御性不变量，由 `with_defaults` 与单测保证）；
    /// 若传入非法值本函数不 panic，但 `tick` 行为可能退化为「几乎立即超时」，请勿违反。
    pub const fn new(interval_ms: u64, timeout_ms: u64) -> Self {
        Heartbeat {
            interval_ms,
            timeout_ms,
            last_pong_ms: 0,
            armed: false,
            flagged: false,
        }
    }

    /// 用建议默认参数（interval=2000, timeout=4000）构造。
    pub const fn with_defaults() -> Self {
        Self::new(Self::DEFAULT_INTERVAL_MS, Self::DEFAULT_TIMEOUT_MS)
    }

    /// 是否已建立连接、开始计心跳。
    pub const fn is_armed(&self) -> bool {
        self.armed
    }

    /// 是否已上报过本轮超时（诊断用）。
    pub const fn is_flagged(&self) -> bool {
        self.flagged
    }

    /// 连上 COM 后启动：把 `last_pong` 设到 `now`，清 `flagged`，进入 armed。
    pub fn arm(&mut self, now: u64) {
        self.armed = true;
        self.last_pong_ms = now;
        self.flagged = false;
    }

    /// 断开时停表：不再判超时（armed=false，flagged 清零）。
    pub fn disarm(&mut self) {
        self.armed = false;
        self.flagged = false;
    }

    /// 收到 PONG：续命（刷新 `last_pong`）+ 清 `flagged`，允许下次超时再次上报。
    pub fn on_pong(&mut self, now: u64) {
        self.last_pong_ms = now;
        self.flagged = false;
    }

    /// 推进时钟，纯计时器：
    /// - 未 `armed` 或已 `flagged` → 返回 `None`；
    /// - 已 `armed` 且 `now - last_pong > timeout_ms` 且尚未 `flagged`
    ///   → 返回 `Some(())`（超时），并置 `flagged` 防重复上报。
    ///
    /// 边界：恰好 `now - last_pong == timeout_ms` **不报**（必须严格大于）。
    pub fn tick(&mut self, now: u64) -> Option<()> {
        if !self.armed || self.flagged {
            return None;
        }
        if now.saturating_sub(self.last_pong_ms) > self.timeout_ms {
            self.flagged = true;
            Some(())
        } else {
            None
        }
    }

    /// 编排层用：距上次 PONG 是否已到「该发下一个 PING」的时刻（副作用由编排层兑现，不在此发）。
    /// 仅 `armed` 且 `now - last_pong >= interval_ms` 时返回 `true`。
    ///
    /// 把「发 PING」从 `tick` 里分离出来，保证 `tick` 是纯计时器、单测可确定性验证「何时该发」。
    pub fn should_ping(&self, now: u64) -> bool {
        self.armed && now.saturating_sub(self.last_pong_ms) >= self.interval_ms
    }

    /// 把超时信号转成 `state_machine::Event`（衔接阶段 7 编排层直接消费）。
    pub const fn to_event() -> Event {
        Event::HeartbeatTimeout
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ===================== 5.4 单测（目标 ≥ 8，本组 10 例） =====================

    /// 正常保活：arm 后连续 tick 未超 timeout → 全 None；on_pong 续命后继续保活。
    #[test]
    fn keepalive_no_timeout() {
        let mut h = Heartbeat::with_defaults();
        h.arm(0);
        assert_eq!(h.tick(1000), None); // 1000 < 4000
        assert_eq!(h.tick(2000), None); // 2000 < 4000
        assert_eq!(h.tick(3000), None); // 3000 < 4000
        h.on_pong(3500); // 续命
        assert_eq!(h.tick(5500), None); // 5500-3500=2000 < 4000
        assert!(!h.is_flagged());
    }

    /// 超时触发：arm 后一直不发 PONG，越过 timeout 的首次 tick 返回 Some(())。
    #[test]
    fn timeout_triggers_once_crossing() {
        let mut h = Heartbeat::with_defaults();
        h.arm(0);
        assert_eq!(h.tick(4001), Some(())); // 4001-0=4001 > 4000
        assert!(h.is_flagged());
    }

    /// 超时只报一次：flagged 后即便继续 tick 也不再报（防每毫秒重复触发）。
    #[test]
    fn timeout_reports_only_once() {
        let mut h = Heartbeat::with_defaults();
        h.arm(0);
        assert_eq!(h.tick(4001), Some(()));
        assert_eq!(h.tick(4100), None);
        assert_eq!(h.tick(4200), None);
        assert!(h.is_flagged());
    }

    /// on_pong 复位：超时后收到 PONG → flagged 清，需再等一个 timeout 才再报。
    #[test]
    fn on_pong_resets_flag_and_countdown() {
        let mut h = Heartbeat::with_defaults();
        h.arm(0);
        assert_eq!(h.tick(4001), Some(())); // 首报
        h.on_pong(5000); // 续命
        assert!(!h.is_flagged());
        // 边界：5000 + 4000 = 9000 恰好不报
        assert_eq!(h.tick(9000), None);
        // 越过边界再报一次
        assert_eq!(h.tick(9001), Some(()));
    }

    /// 未 arm 不计心跳：未调用 arm 时，tick 永不报超时。
    #[test]
    fn not_armed_does_not_tick() {
        let mut h = Heartbeat::with_defaults();
        assert!(!h.is_armed());
        assert_eq!(h.tick(100_000), None);
        // arm 后再 disarm，也应停表
        h.arm(0);
        assert!(h.is_armed());
        h.disarm();
        assert!(!h.is_armed());
        assert_eq!(h.tick(200_000), None);
    }

    /// disarm 后停表：arm 后 disarm，tick 不再报超时。
    #[test]
    fn disarm_stops_watchdog() {
        let mut h = Heartbeat::with_defaults();
        h.arm(0);
        h.disarm();
        assert_eq!(h.tick(10_000), None);
    }

    /// 边界：now - last_pong == timeout_ms 恰好不报（必须严格大于）。
    #[test]
    fn boundary_exact_timeout_not_reported() {
        let mut h = Heartbeat::with_defaults();
        h.arm(0);
        assert_eq!(h.tick(4000), None); // 4000-0 == 4000，不报
        assert_eq!(h.tick(4001), Some(())); // 严格大于才报
    }

    /// 时间间隔不变量：默认参数满足 timeout > interval（防御性）。
    #[test]
    fn default_params_satisfy_invariant() {
        let h = Heartbeat::with_defaults();
        assert!(h.timeout_ms > h.interval_ms, "timeout 必须大于 interval");
        assert_eq!(h.interval_ms, 2000);
        assert_eq!(h.timeout_ms, 4000);
    }

    /// should_ping 分离副作用：arm 把 last_pong 设为 now，需满一个 interval 才该发 PING。
    #[test]
    fn should_ping_respects_interval() {
        let mut h = Heartbeat::with_defaults();
        h.arm(0);
        // 刚 arm：周期未过，不应立刻重发（首 Ping 由编排层在连接时单独发）
        assert!(!h.should_ping(0)); // 0 - 0 = 0 < 2000
        assert!(!h.should_ping(1999)); // 未到 2000
        assert!(h.should_ping(2000)); // 恰好一个周期
        // 收到 PONG 续命后，重置计时
        h.on_pong(3500);
        assert!(!h.should_ping(3500 + 1999)); // 5499 < 5500
        assert!(h.should_ping(3500 + 2000)); // 5500 >= 5500
    }

    /// to_event 映射：超时信号直接对应 state_machine::Event::HeartbeatTimeout（衔接阶段 7）。
    #[test]
    fn to_event_is_heartbeat_timeout() {
        assert_eq!(Heartbeat::to_event(), Event::HeartbeatTimeout);
    }

    /// 自定义短时参数也可正确超时（验证 new 不依赖默认值）。
    #[test]
    fn custom_params_timeout_works() {
        let mut h = Heartbeat::new(500, 1000);
        h.arm(100);
        assert_eq!(h.tick(1099), None); // 999 < 1000
        assert_eq!(h.tick(1101), Some(())); // 1001 > 1000
    }
}
