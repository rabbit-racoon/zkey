//! 断线检测与重连策略（阶段 5.5）—— **纯函数**。
//!
//! 把「COM 口没了 / 写失败 / 读错误」抽象成**重连状态机纯逻辑**，与具体串口头脱钩——
//! 可单测「连续错误怎么退避、端口重现怎么重连」。真实错误由 5.6 的读/写层产生并喂进来。
//!
//! **本模块完全自治**：只产出 [`LinkState`]，不依赖 `state_machine`（与后者的依赖仅在 5.3 的
//! `to_state_event`）。编排层（阶段 7）据 `LinkState` 同步发
//! `Event::UsbDisconnected` / `Event::UsbConnected` 给 `Machine`。
//!
//! **红线（见 `docs/phase5.md` 附 2）**：不依赖 `windows`、不调 `Instant::now()`，全部接收 `now: u64`；
//! 不把「重连」本身写死成无限重试（见 `max_retries` + `on_port_seen` 的「端口重现才给机会」）。

/// 物理串口链路状态（**注意**：这是「物理串口」层，与 `state-machine` 的「应用捕获」层
/// 是两套语义——串口断了必然导致应用回 `Disconnected`，但应用 `Disconnected` 不一定串口立刻重连）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkState {
    /// 已断开（可能主动放弃：连续错误超上限；或尚未连接）。
    Disconnected,
    /// 已成功打开端口。
    Connected,
    /// 正在退避等待下次重连尝试。
    Reconnecting,
}

/// 重连策略。所有时间用 `u64` 毫秒参数注入，无任何时间源依赖。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ReconnectPolicy {
    /// 连续失败上限：超过则保持 `Disconnected`，不再自动重试（避免无限重试空耗资源）。
    max_retries: usize,
    /// 退避基础值（线性退避 `retry_delay_ms × attempt`）。
    retry_delay_ms: u64,
    /// 当前连续失败次数（成功连接或端口重现时清零）。
    attempt: usize,
    /// 当前状态。
    state: LinkState,
    /// 下次允许尝试重连的时刻（now 注入）。
    next_try_ms: u64,
}

impl ReconnectPolicy {
    /// 用「最大重试次数」与「退避基础值」构造（纯数据，无副作用）。
    pub const fn new(max_retries: usize, retry_delay_ms: u64) -> Self {
        ReconnectPolicy {
            max_retries,
            retry_delay_ms,
            attempt: 0,
            state: LinkState::Disconnected,
            next_try_ms: 0,
        }
    }

    /// 当前链路状态。
    pub const fn state(&self) -> LinkState {
        self.state
    }

    /// 当前连续失败次数（诊断用）。
    pub const fn attempt(&self) -> usize {
        self.attempt
    }

    /// 下次允许尝试重连的时刻（now 注入；诊断用）。
    pub const fn next_try_ms(&self) -> u64 {
        self.next_try_ms
    }

    /// 收到一次 IO 错误：
    /// - `attempt++`；
    /// - 若未超上限（`attempt <= max_retries`）→ `Reconnecting`（按 `schedule` 设 `next_try`）；
    /// - 否则 → `Disconnected`（放弃自动重试，等端口重现才给机会）。
    pub fn on_error(&mut self, now: u64) -> LinkState {
        self.attempt += 1;
        if self.attempt > self.max_retries {
            self.state = LinkState::Disconnected;
            self.next_try_ms = 0; // 不再重试
        } else {
            self.schedule(now);
            self.state = LinkState::Reconnecting;
        }
        self.state
    }

    /// 端口重新出现在枚举里：清零 `attempt`，允许立即/尽快重连。
    ///
    /// 仅当**未处于 `Connected`** 时才生效（已连接时无需重连，幂等返回 `Connected`，
    /// 避免「端口重现」事件把健康链路误降级）。给一次机会后进入 `Reconnecting`，
    /// `next_try = now`（编排层 `should_retry(now)` 立即为真）。
    pub fn on_port_seen(&mut self, now: u64) -> LinkState {
        if self.state == LinkState::Connected {
            return self.state; // 已连接：端口重现不降级
        }
        self.attempt = 0;
        self.next_try_ms = now;
        self.state = LinkState::Reconnecting;
        self.state
    }

    /// 成功打开端口：清零 `attempt`，进入 `Connected`。
    pub fn on_connected(&mut self) -> LinkState {
        self.attempt = 0;
        self.next_try_ms = 0;
        self.state = LinkState::Connected;
        self.state
    }

    /// 编排层轮询：若处于 `Reconnecting` 且 `now >= next_try` → 返回 `true`（该发起重连了）。
    /// 其它状态恒返回 `false`（防止对 `Connected`/`Disconnected` 误触发重连）。
    pub fn should_retry(&self, now: u64) -> bool {
        self.state == LinkState::Reconnecting && now >= self.next_try_ms
    }

    /// 推进退避：把 `next_try` 设到 `now + retry_delay_ms × attempt`（线性退避，上限可控）。
    fn schedule(&mut self, now: u64) {
        self.next_try_ms = now.saturating_add(self.retry_delay_ms.saturating_mul(self.attempt as u64));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ===================== 5.5 单测（目标 ≥ 8，本组 10 例） =====================

    /// 成功连接：进入 Connected，attempt 清零。
    #[test]
    fn on_connected_resets_and_connects() {
        let mut p = ReconnectPolicy::new(3, 1000);
        let s = p.on_connected();
        assert_eq!(s, LinkState::Connected);
        assert_eq!(p.state(), LinkState::Connected);
        assert_eq!(p.attempt(), 0);
        assert_eq!(p.next_try_ms(), 0);
    }

    /// 单次错误 → 进入重连，attempt=1，next_try = now + delay×1。
    #[test]
    fn single_error_goes_reconnecting() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        let s = p.on_error(100);
        assert_eq!(s, LinkState::Reconnecting);
        assert_eq!(p.attempt(), 1);
        assert_eq!(p.next_try_ms(), 100 + 1000); // 1100 = now(100) + delay(1000)*attempt(1)
    }

    /// 退避递增：连续 3 次错误，attempt 线性增大，next_try 随 attempt 严格递增。
    #[test]
    fn backoff_increases_linearly_with_attempt() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        assert_eq!(p.on_error(100), LinkState::Reconnecting); // attempt=1, next=1100
        let n1 = p.next_try_ms();
        assert_eq!(p.attempt(), 1);
        assert_eq!(n1, 1100);

        assert_eq!(p.on_error(500), LinkState::Reconnecting); // attempt=2, next=500+2000=2500
        let n2 = p.next_try_ms();
        assert_eq!(p.attempt(), 2);
        assert_eq!(n2, 2500);

        assert_eq!(p.on_error(900), LinkState::Reconnecting); // attempt=3, next=900+3000=3900
        let n3 = p.next_try_ms();
        assert_eq!(p.attempt(), 3);
        assert_eq!(n3, 3900);

        // 严格递增（线性退避）
        assert!(n1 < n2 && n2 < n3);
    }

    /// 超限放弃：第 max_retries+1 次错误 → Disconnected（不再重试）。
    #[test]
    fn exceeds_max_retries_gives_up() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        assert_eq!(p.on_error(100), LinkState::Reconnecting); // 1
        assert_eq!(p.on_error(200), LinkState::Reconnecting); // 2
        assert_eq!(p.on_error(300), LinkState::Reconnecting); // 3 == max_retries
        let s = p.on_error(400); // 4 == max_retries+1 → 放弃
        assert_eq!(s, LinkState::Disconnected);
        assert_eq!(p.state(), LinkState::Disconnected);
        assert_eq!(p.attempt(), 4);
        // 放弃后不应再触发重连
        assert!(!p.should_retry(999_999));
    }

    /// 端口重现：Disconnected 下 on_port_seen → Reconnecting，attempt 清零，立即可重试。
    #[test]
    fn port_seen_after_giveup_reconnects() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        for _ in 0..4 {
            p.on_error(0);
        } // 放弃 → Disconnected
        assert_eq!(p.state(), LinkState::Disconnected);

        let s = p.on_port_seen(500);
        assert_eq!(s, LinkState::Reconnecting);
        assert_eq!(p.attempt(), 0);
        assert_eq!(p.next_try_ms(), 500); // 立即
        assert!(p.should_retry(500)); // 编排层此刻就该重连
    }

    /// should_retry 门控：Reconnecting + now<next_try → false；now>=next_try → true。
    #[test]
    fn should_retry_gates_on_next_try() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        p.on_error(100); // next_try=1100
        assert!(!p.should_retry(100)); // 100 < 1100
        assert!(!p.should_retry(1099));
        assert!(p.should_retry(1100)); // 恰好边界
        assert!(p.should_retry(2000));
    }

    /// should_retry 在非 Reconnecting 状态恒 false（Connected / Disconnected 不误触发）。
    #[test]
    fn should_retry_false_when_not_reconnecting() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        assert!(!p.should_retry(1_000_000)); // Connected
        for _ in 0..4 {
            p.on_error(0);
        }
        assert_eq!(p.state(), LinkState::Disconnected);
        assert!(!p.should_retry(1_000_000)); // Disconnected（已放弃）
    }

    /// 重连成功后清零：Reconnecting → on_connected → attempt=0、state=Connected。
    #[test]
    fn reconnect_success_clears_attempt() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        p.on_error(100); // Reconnecting, attempt=1
        assert_eq!(p.state(), LinkState::Reconnecting);
        let s = p.on_connected(); // 重连成功
        assert_eq!(s, LinkState::Connected);
        assert_eq!(p.attempt(), 0);
        assert_eq!(p.state(), LinkState::Connected);
    }

    /// 端口重现幂等：已 Connected 时 on_port_seen 不降级（端口重现 ≠ 链路丢失）。
    #[test]
    fn port_seen_when_connected_is_idempotent() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        let s = p.on_port_seen(1234);
        assert_eq!(s, LinkState::Connected);
        assert_eq!(p.state(), LinkState::Connected);
        assert_eq!(p.attempt(), 0);
    }

    /// 端口消失不在此层建模：本层没有「端口消失」方法，无外部事件时状态保持，不自动断/重连。
    /// 端口消失由编排层先 `on_error` / 显式 `Disconnected` 触发（见 5.6 / 阶段 7）。
    #[test]
    fn port_loss_not_modeled_here() {
        let mut p = ReconnectPolicy::new(3, 1000);
        p.on_connected();
        // 没有任何错误事件进来 → 始终保持 Connected、不自动重连
        assert_eq!(p.state(), LinkState::Connected);
        assert!(!p.should_retry(1_000_000));
    }
}
