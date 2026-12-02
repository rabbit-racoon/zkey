# 阶段 7：托盘与整体编排（`tray` + `pc-remote` 二进制）· 单步分解（phase7）

> 来源：`docs/plan.md` 第 6 节「阶段 7：托盘与整体编排（`tray` + `pc-remote` 二进制）」+ §5.1（crate 划分 / 依赖方向）+ §5.2（状态机）+ §5.3（测试策略）+ §7（风险：`tray-icon` 锁版本、LL 钩子独立线程不阻塞消息泵、`Arc<Mutex<>>` 谨慎），并落实 `docs/phase6.md` 附 3「阶段 7 衔接」与 §6.10 留下的观察项。
> 版本：v1.0　|　日期：2026-10-28
> 说明：把「阶段 7」拆解为 **8 个可独立验证的单步**。每步给出目标、具体操作、验收命令、前置依赖、风险与状态，便于逐条执行、逐条打勾。
> 前置：阶段 4（`hid-translator` / `state-machine` 纯逻辑全绿）、阶段 5（`serial-com` 物理链路 + 心跳 + 重连 + `ComLink` 写出）、阶段 6（`input-hook` + `hotkey` 真机验收通过）全部完成。本阶段**不新增协议、不改固件**，只做「把已有零件装成一台能常驻的机器」——产出可运行二进制 `pc-remote.exe`。

---

## 7.0 总览

阶段 7 是**最后一个 crate 拼装阶段**：新建两个 Windows 绑定 crate —— `tray`（系统托盘常驻 + 右键菜单 / 双击切换）与 `pc-remote`（bin，单一消息循环编排全局），把阶段 4/5/6 已经各自验证过的零件串成一条完整链路：

```
[PC 键鼠] → input-hook(LL 钩子) ─┐
[全局热键] → hotkey(K/Q) ────────┤
[COM3 上行] → serial-com(读) ────┼→ pc-remote 主线程事件循环 → Machine::handle → 兑现 Effects
[托盘菜单/双击] → tray ──────────┘                              │
                                                                ├→ serial-com(写) → COM3 → ESP32-C3 → BLE HID → 手机
                                                                └→ tray(图标/tooltip/菜单勾选)
```

本阶段同样**无法全量 `cargo test`**（托盘必须真实 Windows 桌面会话）。延续阶段 4/5/6「**能纯逻辑就纯逻辑**」的哲学，把「菜单 id → 动作」「`TrayState` → 文案 / 菜单可用项」「`AppEvent` + `Effects` → 对宿主的动作序列」抽成**与 OS 无关的纯函数 / 可注入 `Host` trait**，这部分可在任何平台 `cargo test`；只有「真正建托盘 / 建图标 / 起消息泵」那层才碰 `tray-icon` 与 `windows`，留作手动验收。

**六条核心设计决策（先理解再动手）**：

1. **单一消息循环 + 单一写者**：所有跨线程输入（钩子帧 / 热键信号 / 托盘菜单 / 串口上行 / 心跳超时）统一经 `mpsc::SyncSender<AppEvent>` 汇聚到**主线程**；`Machine` / `Translator` / `SerialPortWriter` **只在主线程持有**。写串口的唯一出口是主线程——阶段 6 的 harness 是「钩子线程直写」，阶段 7 改为「钩子线程投事件、主线程写」，消除多写者竞争。
2. **钩子回调里绝不加锁、绝不做 IO**：`HookSink::is_capturing()` 用 **`Arc<AtomicBool>` 快照**（主线程兑现 `Effects` 后更新镜像），`emit_frames` 用 `try_send`（通道满则丢帧并计数）。理由：LL 钩子回调运行在系统回调超时窗口内，一旦被 Mutex 或阻塞 `send` 卡住，Windows 可能静默卸载钩子 → 表现为「捕获几秒后突然失效」。这是阶段 6 harness（`Arc<Mutex<Shared>>`）到正式编排层**必须升级**的一点。
3. **三条消息泵，各走各的线程**：`input-hook::install`（自带泵，阶段 6 已实现）、`hotkey::HotkeySet::run`（自带泵）、**主线程**（托盘事件循环，`tray-icon` 明确要求：Windows 上创建 `TrayIcon` 的线程必须有事件循环）。三条泵互不阻塞；主线程泵用 `PeekMessageW` 非阻塞版本，保证每轮循环都能轮询 channel 与串口。
4. **`tray` 只依赖 `state-machine`（`TrayState`）+ `tray-icon`**：`tray` **不依赖** `serial-com` / `input-hook` / `hid-translator`。它只吐 `TrayAction`（`Capture`/`Release`/`Toggle`/`Quit`），由 `pc-remote` 翻译成 `state_machine::Event` 喂状态机。保持 plan §5.1 依赖方向无环。
5. **`Effects` 兑现任物抽成 `Host` trait**：`Runtime { machine, translator, heartbeat }` 提供 `handle(ev, &mut dyn Host)`，`Host` 承担全部副作用（写帧 / 开关钩子 / 刷新托盘 / 心跳启停）。测试注入 `FakeHost` 记录动作序列 → **编排层可在无 Windows 交互的情况下断言**（这是本阶段最重要的可测性设计）。
6. **COM3 句柄长持、绝不反复开关**：本机实测「打开 → 发送 → 关闭」会**复位 ESP32-C3 并断开 BLE**（phase6 §6.10.2）。因此阶段 7 的串口线程**只负责「检测 + 重连 + 打开」**，打开成功后把 `Box<dyn SerialPort>` **所有权移交主线程**并长持；`try_clone()` 会二次 `CreateFile`（等于再复位一次），**禁止使用**。重连只在真正断线后触发。

> ⚠️ **与阶段 6 的衔接（来自 phase6 附 3）**：阶段 7 = 阶段 6 §6.7 联合 harness 的「正式版」——把 `HookSink` / `hotkey` 回调、`Machine::handle` 的 `Effects` 兑现全部收进编排层，并加托盘 UI。阶段 6 验证过的「捕获 / 屏蔽 / Q 可达」行为可直接继承。
> ⚠️ **阶段 6 留下的两个尾巴，本阶段必须闭合**：① 组合键帧流未见 Alt（`mod=0x04`）的 down/up 帧 —— 7.7 端到端验收时确认；② `NACK(KBD_FULL)` 的处理（phase5 明确「留给编排层」）—— 7.4/7.5 落实。

| 单步 | 一句话目标 | 关键验收 | 技术栈 |
| --- | --- | --- | --- |
| 7.1 | `tray` 引入 `tray-icon` + 拆模块 + 图标资源 + 删占位测试 | `cargo build -p tray` 通过；`cargo tree` 仅 `state-machine` + `tray-icon` | Rust + Windows |
| 7.2 | `tray` 纯逻辑：菜单 id→动作、`TrayState`→文案/菜单可用项 | ≥8 条跨平台单测全绿 | Rust 纯逻辑 |
| 7.3 | `tray` Windows 绑定：托盘图标 + 右键菜单 + 非阻塞事件泵 + harness | 手动看到托盘图标，右键菜单项可点、日志打印动作 | Windows 绑定 |
| 7.4 | `pc-remote` 编排骨架：`AppEvent` + `Runtime` + `Host` trait + `Effects` 兑现（可注入单测） | `Runtime` 纯逻辑 ≥12 单测全绿（FakeHost 断言动作序列） | Rust 纯逻辑 + Rust |
| 7.5 | 串口链路线程：枚举/打开/读/PING-PONG/心跳/重连 → `AppEvent` | 插拔 USB → 状态机正确回到/离开 `Disconnected`（代码+单测 ✅，插拔真机 ⏳） | Windows 绑定 |
| 7.6 | 主线程事件循环：汇聚 + 兑现 + 托盘刷新 + 优雅退出 | `pc-remote` 可常驻、可托盘退出、退出前发 `RELEASE_ALL`（常驻冒烟 ✅，托盘目视 ⏳） | 全链路 |
| 7.7 | 钩子/热键接线（`HookSink` + `HotkeySet`）+ `pc-remote.exe` 端到端 | K 接管 / Q 释放 / 再 K 免重配对；手机同步 | 全链路真机 |
| 7.8 | 全量 `build`/`clippy`/`tree`/`test` 收口 + `--release` + 阶段判定 | workspace 全绿；`pc-remote.exe` 可分发运行 | 全链路 |

> 验收汇总：本阶段全部完成 ⟺ plan 验收汇总表阶段 7 标准满足——**托盘常驻；`K` 接管、`Q` 释放、`K` 再接管免重配对**。
>
> **当前进度**：未开工（本文件为计划分解，2026-10-28 建立）。

---

## 7.1 `tray` 引入 `tray-icon` 依赖 + 拆模块 + 图标资源 + 删占位测试

- **目标**：把 `tray` 从占位骨架变成有真实 Windows 依赖、清晰模块划分与图标资源的空实现；同时在根 `Cargo.toml` 锁版本。先定依赖与结构，再逐一填肉。
- **依赖方向（务必遵守）**：
  ```
  serial-protocol        （零依赖，协议单一事实来源）
        ▲
        │
  state-machine          ← 纯逻辑（TrayState / Event，阶段 4 已绿）
        ▲
        │
      tray               ← 本步 Windows 绑定 crate（+ tray-icon）
        ▲
        │
    pc-remote（7.4 起）
  ```
  - `tray` 在 `[dependencies]` 加 `state-machine = { workspace = true }`、`tray-icon`。**不引 `serial-com` / `input-hook` / `hid-translator`**（plan §5.1）。
- **操作**：
  1. 根 `pc-app/Cargo.toml` 的 `[workspace.dependencies]` 锁定（plan §7 强调锁版本）：
     ```toml
     # 阶段 7 统一锁版本；tray-icon 迭代快，升版需回归 7.3（菜单 API 与事件模型变动频繁）。
     tray-icon = "0.26"   # 执行时以 crates.io 当时最新稳定为准（2026-10 实测 0.26.1），写进 Cargo.lock 后不再动
     ```
     并把 `tray` 登记进 `[workspace.dependencies]`（`tray = { path = "tray" }`），供 `pc-remote` 用 `workspace = true` 引用（与阶段 6 对 `hotkey` 的处理一致）。
  2. `tray/Cargo.toml`：
     ```toml
     [dependencies]
     state-machine = { workspace = true }
     tray-icon     = { workspace = true }
     ```
  3. **图标资源**：工作区已有 `src/zkey-tray-icon.ico`（29 KB）与 `src/zkey-tray-icon.png`。复制到 `pc-app/tray/assets/tray.ico`（建议同时留 `tray.png` 备用），并在 `lib.rs` 里用编译期绝对路径引用：
     ```rust
     pub const ICON_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/tray.ico");
     ```
     ⚠️ 这是**开发态路径**（`CARGO_MANIFEST_DIR` 在最终用户机器上不存在）。阶段 8 处理「单文件分发时的图标内嵌」（届时改 `include_bytes!` + `Icon::from_rgba` 或直接随 exe 附带 assets 目录）。本阶段**不**为此引入 `image`/`png` 解码依赖。
  4. `tray` 模块骨架（本步只保证编译）：
     - `src/lib.rs` —— `//!` 契约 + re-export + `TrayAction` / `Error` + **纯逻辑函数**（7.2）
     - `src/win.rs` —— `#[cfg(windows)]` Windows 绑定：`Tray` 结构（建图标 / 建菜单 / 非阻塞泵 / `set_state`）（7.3）
  5. 删除占位测试 `skeleton_compiles`（与阶段 4/5/6 同款处理，避免污染用例计数）。
- **单元测试清单（本步 ≥ 2）**：`cargo build -p tray` 通过即 0 失败；加 1 个 `lib` 层契约测试（`TrayAction` 可 `Debug+PartialEq`、`Error` 可 `Debug+PartialEq`）、1 个 7.2 预置的不变量测试（先写最小版本，7.2 补全）。
- **验收**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo build -p tray
  cargo tree -p tray          # 应仅含 state-machine 与 tray-icon 及其传递依赖；无 serial-com / input-hook
  ```
- **前置**：阶段 4（`state-machine`）、阶段 6（workspace 已锁 `windows` 0.58）。
- **风险**：
  - ⚠️ **`tray-icon` 版本与 API 变动快**：0.22 → 0.26 期间菜单模块（`muda`）与事件模型有调整。首次锁定后**不要升主/次版本**；若必须升，回归 7.3 全部手动路径。
  - `tray-icon` 内部会拉自己的 `windows-sys`，与 workspace 的 `windows 0.58` **并存属于正常**（不同 crate 不同版本），不必强行统一。
  - 图标格式：Windows 托盘建议 `.ico`（含 16/32 尺寸）。若现成 ico 尺寸不全导致显示模糊，用系统自带画图另存多尺寸，或先用 `tray.png`（`Icon::from_path` 也支持 PNG，内部会转）。
  - 不要把图标放 `src/` 根（会被当成源码目录语义），统一放 `assets/`。
- **状态**：✅ **已完成（2026-10-28）**。执行记录：
  - 根 `Cargo.toml` 的 `[workspace.dependencies]` 新增 `tray = { path = "tray" }` 与 `tray-icon = "0.26"`（解析为 **0.26.1**，菜单子依赖 `muda 0.21.2`）。
  - `tray/Cargo.toml` 依赖 `state-machine` + `tray-icon`（各 `{ workspace = true }`）；7.3 追加了 `windows`（非阻塞泵用，见 §7.3）。
  - 图标资源：`src/zkey-tray-icon.ico/.png` → `pc-app/tray/assets/tray.ico` / `tray.png`（29 KB / 28 KB）。
  - 模块骨架：`lib.rs`（契约 + `TrayAction` / `Error` / `ICON_PATH` / `MENU_ID_*` 常量）+ `win.rs`（`#[cfg(windows)]`，7.1 只实装 `load_icon()` 验证依赖可用）。
  - 占位测试 `skeleton_compiles` 已删除，替换为 3 条契约/不变量测试（含 `icon_path_points_into_assets_and_exists` 防图标复制遗漏）。
  - 验收：`cargo build -p tray` ✅；`cargo test -p tray` **3 passed / 0 failed** ✅；`cargo tree -p tray` = `state-machine`（→`serial-protocol`）+ `tray-icon`（→crossbeam-channel/muda/once_cell/thiserror/windows-sys），**无 `serial-com` / `input-hook` / `hid-translator`** ✅；`cargo clippy -p tray --all-targets` 零代码级 warning ✅（仅环境性 incremental lock `os error 5`，与阶段 3/5/6 同源，非代码问题）。

---

## 7.2 `tray` 纯逻辑：菜单 id → 动作、`TrayState` → 文案 / 菜单可用项

- **目标**：把「用户点了哪个菜单项」与「当前状态该怎么显示」抽成**纯函数**，不建真实托盘即可穷举断言。这是本阶段在 CI 上能自动测的主要部分之一，也是 7.3 的行为规格。
- **操作**（`src/lib.rs`，**不引用 `tray-icon` / `windows` 类型**，只用 `state_machine::TrayState` 与字符串 id）：
  ```rust
  pub use state_machine::TrayState;

  /// 托盘交互动作（纯数据，由 pc-remote 翻译成 state_machine::Event）。
  #[derive(Clone, Copy, PartialEq, Eq, Debug)]
  pub enum TrayAction {
      Capture,   // 菜单「接管手机」/ 双击（空闲态）
      Release,   // 菜单「释放控制」/ 双击（捕获态）
      Toggle,    // 双击图标：由 Runtime 按当前状态决定
      Quit,      // 菜单「退出」
  }

  /// 菜单项 id（与 7.3 建菜单时用的 id 字符串一一对应，单一事实来源）。
  pub const MENU_ID_CAPTURE: &str = "capture";
  pub const MENU_ID_RELEASE: &str = "release";
  pub const MENU_ID_STATUS:  &str = "status";
  pub const MENU_ID_QUIT:    &str = "quit";

  /// 纯函数：菜单 id → 动作；未知 id（含禁用的 status）返回 None。
  pub fn menu_id_to_action(id: &str) -> Option<TrayAction> {
      match id {
          MENU_ID_CAPTURE => Some(TrayAction::Capture),
          MENU_ID_RELEASE => Some(TrayAction::Release),
          MENU_ID_QUIT    => Some(TrayAction::Quit),
          _ => None,
      }
  }

  /// 纯函数：状态 → tooltip 文案（用户第一眼看到的状态）。
  pub fn state_tooltip(s: TrayState) -> &'static str {
      match s {
          TrayState::Disconnected  => "PC-BT-Remote：未连接设备",
          TrayState::ConnectedIdle => "PC-BT-Remote：已连接 · 空闲（Ctrl+Alt+Shift+K 接管）",
          TrayState::Capturing     => "PC-BT-Remote：已接管手机（Ctrl+Alt+Shift+Q 释放）",
          TrayState::Released      => "PC-BT-Remote：已释放 · BLE 保持（再按 K 重新接管）",
      }
  }

  /// 纯函数：状态 → (「接管」是否可用, 「释放」是否可用)。
  /// 规则：仅 ConnectedIdle / Released 可接管；仅 Capturing 可释放；Disconnected 两者皆灰。
  pub fn menu_enabled(s: TrayState) -> (bool, bool) {
      match s {
          TrayState::Disconnected  => (false, false),
          TrayState::ConnectedIdle => (true,  false),
          TrayState::Capturing     => (false, true),
          TrayState::Released      => (true,  false),
      }
  }

  /// 纯函数：双击图标 → 应发的动作（状态相关折叠，pc-remote 直接消费）。
  pub fn double_click_action(s: TrayState) -> Option<TrayAction> {
      match s {
          TrayState::ConnectedIdle | TrayState::Released => Some(TrayAction::Capture),
          TrayState::Capturing                           => Some(TrayAction::Release),
          TrayState::Disconnected                        => None,
      }
  }
  ```
- **单元测试清单（目标 ≥ 8，跨平台可跑）**：

  | 类别 | 用例 |
  | --- | --- |
  | id→动作 | `menu_id_to_action("capture")`→`Some(Capture)`；`"release"`→`Some(Release)`；`"quit"`→`Some(Quit)` |
  | 未知 id | `"status"`→`None`（状态项不可点）；`""`/`"bogus"`→`None` |
  | tooltip | 四态各返回非空且含关键字（未连接 / 空闲 / 接管 / 释放） |
  | 菜单可用 | `ConnectedIdle`→`(true,false)`；`Capturing`→`(false,true)`；`Released`→`(true,false)`；`Disconnected`→`(false,false)` |
  | 双击 | `ConnectedIdle`/`Released`→`Capture`；`Capturing`→`Release`；`Disconnected`→`None` |
  | 常量一致 | 7.3 建菜单用的 id 与 `MENU_ID_*` 常量一致（编译期即可保证；加一条断言防手误） |

- **验收**：`cargo test -p tray` 全绿（纯逻辑，Linux/macOS 也能跑）。
- **前置**：7.1。
- **风险**：
  - ⚠️ **`lib.rs` 里不得出现 `tray-icon` 类型**（红线）：纯逻辑层只认字符串 id 与 `TrayState`。真实菜单对象只在 `src/win.rs`（`#[cfg(windows)]`）。
  - ⚠️ 菜单 id 字符串是**跨文件契约**：`win.rs` 建菜单必须用 `MENU_ID_*` 常量，禁止散写字面量，否则 7.2 单测与 7.3 行为会悄悄分叉。
  - `TrayState` 只有 4 态且是 `state_machine` 的类型——`tray` **不要自己再定义一套状态枚举**（避免映射漂移）。
- **状态**：✅ **已完成（2026-10-28）**。执行记录（纯逻辑落在 `tray/src/lib.rs` 的「纯逻辑（7.2）」段，零 `tray-icon` / `windows` 类型）：
  - 实装 4 个纯函数 + 1 个补充函数：`menu_id_to_action` / `state_tooltip` / `status_label`（补充，供 7.3 刷新只读「状态」项文案）/ `menu_enabled` / `double_click_action`。
  - 单测 **11 条新增（累计 14 passed / 0 failed）**，超出 ≥8 的要求：
    `menu_id_to_action_maps_known_ids`、`menu_id_to_action_rejects_status_and_unknown`（含大小写敏感）、`menu_id_constants_match_mapping`（常量与映射互为单一事实来源 + id 互不重复）、`state_tooltip_covers_all_states`、`released_tooltip_advertises_re_capture`（释放态文案必须表达 BLE 保持 / 再按 K）、`status_label_is_distinct_per_state`、`menu_enabled_matrix`、`capturing_state_offers_only_release`、`released_state_allows_recapture`、`double_click_action_folds_by_state`、`double_click_agrees_with_menu_enabled`（双击动作与菜单可用项不得打架）。
  - 验收：`cargo test -p tray` **14 passed / 0 failed** ✅；`cargo clippy -p tray --all-targets` 零 `tray` 代码级 warning ✅；`cargo build --workspace` EXIT=0 ✅。
  - 对 7.3 的约束已固化：菜单项 id 必须用 `MENU_ID_*` 常量建（有 `menu_id_constants_match_mapping` 兜底）；tooltip / status 文案随 `set_state` 走这两个纯函数。

---

## 7.3 `tray` Windows 绑定：图标 + 右键菜单 + 非阻塞事件泵 + 手动 harness

- **目标**：用 `tray-icon` 真正建出系统托盘图标与右键菜单，并提供**非阻塞事件泵**给 7.6 的主循环调用。这是 plan 阶段 7「托盘图标 + 状态」验收的落点。
- **操作**（`src/win.rs`，`#[cfg(windows)]`）：
  1. **建菜单**（`tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem}`）：
     ```
     接管手机 (id="capture")
     释放控制 (id="release")
     ────────────
     状态：已连接 · 空闲 (id="status", set_enabled(false))
     ────────────
     退出 (id="quit")
     ```
     所有 id 用 7.2 的 `MENU_ID_*` 常量。
  2. **建图标**：`TrayIconBuilder::new().with_icon(Icon::from_path(ICON_PATH, None)?).with_menu(...).with_tooltip(state_tooltip(TrayState::Disconnected)).build()`。
  3. **`Tray` 结构**：
     ```rust
     pub struct Tray { icon: TrayIcon, menu: Menu, items: HashMap<&'static str, MenuItem>, state: TrayState }
     impl Tray {
         pub fn new() -> Result<Self, Error>;
         /// 非阻塞泵：PeekMessageW(PM_REMOVE) + TranslateMessage + DispatchMessageW，无消息立即返回。
         /// tray-icon 要求「创建 TrayIcon 的线程必须有事件循环」——本方法就是给主线程每轮调一次的那个泵。
         pub fn pump_once(&mut self);
         /// 排空 tray / menu 事件，经 7.2 纯函数翻译成 TrayAction。
         pub fn poll_actions(&mut self) -> Vec<TrayAction>;
         /// 刷新状态：tooltip + 菜单可用项 + 状态项文案。
         pub fn set_state(&mut self, s: TrayState);
     }
     impl Drop for Tray { /* 逆序释放菜单与图标，避免托盘残留幽灵图标 */ }
     ```
     `poll_actions` 内部：`MenuEvent::receiver().try_recv()` → `menu_id_to_action(&e.id.0)`；`TrayIconEvent::receiver().try_recv()` → 双击事件（仅 `ClickType::Double`）→ `double_click_action(self.state)`。
  4. **手动 harness**（`examples/show_tray.rs`）：建托盘 → 循环 `pump_once()` + `poll_actions()` 并 `println!` 动作 + 每 2 秒轮转一次 `set_state` 演示四态显示 → 收到 `Quit` 退出。
- **单元测试清单**：无自动单测（需真实桌面）；纯逻辑已在 7.2 覆盖。
- **验收（手动）**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo run -p tray --example show_tray
  # ① 屏幕右下角出现图标（注意：可能被折叠进「隐藏的图标」三角里，需展开）
  # ② 右键 → 出现「接管手机 / 释放控制 / 状态(灰) / 退出」四项
  # ③ 点击各项 → 终端打印 TrayAction::{Capture,Release,Quit}
  # ④ tooltip 随 set_state 变化
  ```
- **前置**：7.1、7.2。
- **风险**：
  - ⚠️ **事件循环必须同线程**：`tray-icon` 官方明确「Windows 上创建 `TrayIcon` 的线程必须有 Win32 事件循环」。因此 `Tray` 必须在**主线程**创建，且 7.6 的主循环每轮调 `pump_once()`；若放到后台线程会出现「菜单点不动 / 图标不响应」。
  - ⚠️ **`pump_once` 必须非阻塞**：用 `PeekMessageW`（不是 `GetMessageW`）。一旦阻塞，串口读与 channel 轮询全部停摆。
  - **幽灵图标**：程序异常退出（panic / 被强杀）时托盘图标可能残留，鼠标划过才消失。属 Windows 行为，`Drop` 里显式释放可缓解；开发期遇到不用惊慌。
  - `tray-icon` 的 `MenuEvent::id` 是 `MenuId` 新类型，取 `.0` 得字符串；不同版本字段名可能有出入，以锁定的 0.26 文档为准。
- **状态**：✅ **已完成（2026-10-28）**。执行记录：
  - `tray/src/win.rs` 实装：`load_icon()`、`Tray{icon,_menu,capture,release,status,state}`、`Tray::new()`（建菜单：接管手机 / 释放控制 / ─ / 状态(禁) / ─ / 退出，id 全部引用 `MENU_ID_*` 常量）、`pump_once()`（`PeekMessageW(PM_REMOVE)` 非阻塞排空 + `TranslateMessage`/`DispatchMessageW`）、`poll_actions()`（菜单事件经 `menu_id_to_action`、双击经 `double_click_action`）、`set_state()`（可用项 + 状态项文案 + tooltip）、`Drop`（先 `set_visible(false)`）。
  - `lib.rs` 追加 `#[cfg(windows)] pub use win::Tray;`；依赖追加 `windows`（特性与 `input-hook` 完全一致，避免 windows 多版本重编）。
  - 新增手动 harness `tray/examples/show_tray.rs`（建托盘 → 每 20ms `pump_once`+`poll_actions` → 每 2 秒轮转四态并打印 tooltip → 收到 `Quit` 退出）。
  - **真机短跑验证**（`timeout 14s cargo run -p tray --example show_tray`）：`托盘已创建` 打印成功 → 说明图标加载（29 KB ico）、菜单构建、`TrayIconBuilder::build()`、非阻塞泵全部真实跑通；四态 tooltip 依次轮转（`未连接设备` → `已连接 · 空闲` → `已接管手机` → `已释放 · BLE 保持（再按 K 重新接管）`），循环未被泵阻塞。
  - 验收：`cargo build -p tray --all-targets` ✅；`cargo clippy -p tray --all-targets` **零 `tray` 代码级 warning** ✅（修掉 1 条 `print_literal`）；`cargo tree -p tray` = `state-machine`（→`serial-protocol`）+ `tray-icon`（→muda/crossbeam-channel…）+ `windows 0.58`，**仍无 `serial-com` / `input-hook` / `hid-translator`** ✅。
  - **未能自动验证、留人工**：① 图标是否真的显示在屏幕右下角（可能被折叠进「隐藏的图标」三角）；② 右键菜单四项是否可见可点；③ 点击是否打印 `>>> Capture/Release/Quit`；④ 菜单「退出」后图标是否消失。这四项需真实桌面目视 + 手动点击（下一轮人工验收）。
  - 观察项：被 `timeout` 强杀时 `Drop` 不执行 → 可能留下**幽灵图标**（Windows 行为，鼠标划过即消失）。正式版走托盘「退出」路径，不受影响。

---

## 7.4 `pc-remote` 编排骨架：`AppEvent` + `Runtime` + `Host` trait + `Effects` 兑现（可注入单测）

- **目标**：建立编排层的**纯逻辑内核**——把「事件进来 → 状态机迁移 → 该做哪些动作」做成不依赖 Windows 的 `Runtime`，副作用全部经 `Host` trait 外抛。这样阶段 7 最复杂、最容易出错的部分（兑现表）可以自动断言，托盘/串口那层只剩薄薄一层 IO。
- **依赖登记**（`pc-remote/Cargo.toml`，`pc-remote` 是唯一可依赖全部 crate 的角色，plan §5.1）：
  ```toml
  [dependencies]
  serial-protocol = { workspace = true }
  hid-translator  = { workspace = true }
  state-machine   = { workspace = true }
  serial-com      = { workspace = true }
  input-hook      = { workspace = true }
  hotkey          = { workspace = true }
  tray            = { workspace = true }
  ```
- **操作**（建议 `src/runtime.rs` 放纯逻辑，`src/main.rs` 做 IO 组装）：
  ```rust
  use hid_translator::{FrameBatch, Translator};
  use serial_com::link::LinkEvent;
  use serial_protocol::Encoded;
  use state_machine::{Effect, Event, Machine, TrayState};

  /// 汇聚到主线程的统一事件（各条线程只投事件，不直接改状态）。
  pub enum AppEvent {
      UsbConnected,                 // 串口线程打开成功
      UsbDisconnected,              // 拔线 / IO 错误 / 重连放弃
      Link(LinkEvent),              // PONG→BleLink / NACK / Unexpected
      HeartbeatTimeout,             // 心跳 tick 判定超时
      Hotkey(Event),                // hotkey 线程 / LL 钩子内的 K、Q 信号
      Frames(FrameBatch),           // 钩子线程翻译出的帧批次
      Tray(tray::TrayAction),       // 托盘菜单 / 双击
      Quit,                         // 退出请求
  }

  /// 编排层的全部副作用出口（测试注入 FakeHost 记录动作序列）。
  pub trait Host {
      fn write_frame(&mut self, f: &Encoded);
      fn set_hooks(&mut self, on: bool);
      fn update_tray(&mut self, s: TrayState);
      fn heartbeat(&mut self, on: bool);
  }

  pub struct Runtime { machine: Machine, translator: Translator, hb: serial_com::heartbeat::Heartbeat }

  impl Runtime {
      pub fn handle(&mut self, ev: AppEvent, host: &mut dyn Host) { /* 见下 */ }
  }
  ```
  `handle` 的分派规则（**这是本步的灵魂，逐条写清**）：
  - `UsbConnected` → `machine.handle(Event::UsbConnected)` → 兑现（典型：`heartbeat(true)` + `update_tray(ConnectedIdle)`）
  - `UsbDisconnected` / `HeartbeatTimeout` → `machine.handle(Event::UsbDisconnected | HeartbeatTimeout)` → 兑现
  - `Link(LinkEvent::BleLink{..})` → `to_state_event()` → `Event::BleLink` → 兑现（**只更新 BLE 字段与 tooltip，不改主状态**）
  - `Link(LinkEvent::Nack{ err, .. })` → **仅 `err == serial_protocol::ERR_KBD_FULL`** 时执行「`translator.reset()` 产出的帧逐个写出 + `write_frame(&release_all())`」（phase5 点名留给编排层的动作）；其它 NACK 仅记日志
  - `Hotkey(Event::Capture | Release)` → `machine.handle(ev)` → 兑现
  - `Frames(batch)` → **仅当 `machine.is_capturing()` 才逐帧 `write_frame`**；非捕获态整批丢弃（阶段 4 契约：只有 Capturing 才转发）
  - `Tray(action)` → 翻译成 `Event`：`Capture`→`Event::Capture`、`Release`→`Event::Release`、`Toggle`→按 `is_capturing()` 选 `Release`/`Capture`、`Quit`→退出流程（见 7.6）
  - **兑现表**（直接对应 `state-machine` 的 7 个 `Effect`）：
    | Effect | 动作 |
    | --- | --- |
    | `EnableHooks` | `host.set_hooks(true)`（同时把 `Arc<AtomicBool>` 的「写帧门控」打开） |
    | `DisableHooks` | `host.set_hooks(false)` |
    | `SendReleaseAll` | `host.write_frame(&serial_protocol::release_all())` |
    | `ResetTranslator` | `let b = self.translator.reset();` **产出的帧也要逐帧写出**（否则本地清槽而手机端残留按下键） |
    | `UpdateTray(s)` | `host.update_tray(s)` |
    | `StartHeartbeat` | `self.hb.arm(now);` `host.heartbeat(true)` |
    | `StopHeartbeat` | `self.hb.disarm();` `host.heartbeat(false)` |
- **单元测试清单（目标 ≥ 12，`FakeHost` 断言动作序列，跨平台可跑）**：

  | 类别 | 用例 |
  | --- | --- |
  | 启动链路 | `UsbConnected` → 动作序列恰为 `[heartbeat(true), tray(ConnectedIdle)]`，`state()==ConnectedIdle` |
  | 接管 | `ConnectedIdle` + `Capture` → `[set_hooks(true), tray(Capturing)]` |
  | 释放 | `Capturing` + `Release` → `[set_hooks(false), write(RELEASE_ALL), write(reset 帧...), tray(Released)]` |
  | 帧门控·捕获中 | `Capturing` + `Frames(batch of 2)` → 2 次 `write_frame`，顺序与 batch 一致 |
  | 帧门控·非捕获 | `ConnectedIdle` + `Frames(batch)` → **零写出**（不误发） |
  | BLE 独立 | `Capturing` + `BleLink{connected:true,encrypted:true}` → 主状态**仍 Capturing**，且 `machine.ble().encrypted==true` |
  | 心跳超时 | `Capturing` + `HeartbeatTimeout` → 回 `Disconnected`，`[heartbeat(false), tray(Disconnected)]` |
  | NACK·KBD_FULL | `Nack{err:0x05}` → 写出 `RELEASE_ALL` + translator 清槽帧；`translator.pressed_count()==0` |
  | NACK·其它 | `Nack{err:0x02}`（坏校验）→ **零写出**（不误清键） |
  | 托盘 Toggle | `ConnectedIdle` + `Tray(Toggle)` → 等效 `Capture`；`Capturing` + `Toggle` → 等效 `Release` |
  | 重复 UsbConnected | 已 `ConnectedIdle` 再收 → 幂等，**零动作** |
  | 释放后免重配对 | `Release` 后 `ble()` 仍保持（对应阶段 4 用例 `released_keeps_ble_link` 的编排层版本） |

- **验收**：`cargo test -p pc-remote` 全绿（≥12）；`cargo build -p pc-remote` 通过。
- **前置**：7.1–7.3（`tray` 可用）、阶段 4/5/6 crate 全绿。
- **风险**：
  - ⚠️ **`ResetTranslator` 产出的帧必须写出**：`Translator::reset()` 返回 `FrameBatch`（清 6 键槽的 up 帧）。若只 `reset()` 不写出 → 本地干净、手机端仍按住键 → 再捕获时行为诡异。这是阶段 6 §6.6 已强调的「释放后残留」红线。
  - ⚠️ `Host` trait **不得**引入 `serial-com` 的 `SerialPortWriter` 类型（否则纯逻辑测试被迫拉真实串口）→ `write_frame(&Encoded)` 用 `serial-protocol` 的类型即可。
  - `Effects` 只有 **4 个槽位**（阶段 4 定论）。兑现时**遍历 `iter()`**，不要假设长度；也不要在 `Runtime` 里自己再造一个「效果枚举」。
  - `Heartbeat` 的时间全部由外部注入 `now: u64`（红线：纯逻辑不调 `Instant::now()`）——`Runtime::handle` 需要 `now` 参数时**显式传参**，7.5/7.6 负责取时间。
- **状态**：✅ **已完成（2026-10-28）**。执行记录：
  - **结构决策（与原计划的一处偏差）**：`pc-remote` 拆成 **lib + bin** —— `src/lib.rs`（`pub mod runtime`）+ `src/runtime.rs`（内核）+ `src/main.rs`（IO）。理由：bin crate 里只被测试用到的 `pub` 项会触发 `dead_code`，拆出 lib 后编排内核能干净地长测（7.6 主循环直接 `use pc_remote::runtime` 即可）。
  - 实装：`AppEvent`（8 变体：`UsbConnected`/`UsbDisconnected`/`Link`/`HeartbeatTimeout`/`Hotkey`/`Frames`/`Tray`/`Quit`）、`Host` trait（`write_frame`/`set_hooks`/`update_tray`/`heartbeat`，**不含 `SerialPortWriter` 等真实 IO 类型**）、`Outcome{Continue,Quit}`、`Runtime{machine, translator, hb}` + `handle(ev, host, now)` + `apply(fx, host, now)` 兑现表 + `shutdown()`（捕获中退出先 `Release`）+ `should_ping/heartbeat_timed_out`。
  - `pc-remote/Cargo.toml` 登记 7 个子 crate；根 workspace 补登记 `input-hook`（此前漏了，导致 `workspace = true` 解析失败）。
  - 单元测试 **19 条全绿**（要求 ≥12）：覆盖启动/幂等、接管、释放（`DisableHooks`+`RELEASE_ALL`+清槽+托盘）、捕获中写帧、非捕获丢帧、BLE 不改主状态、释放后 BLE 保持、再接管免重配、心跳超时、心跳 tick 只报一次 + PONG 续命、NACK(KBD_FULL) 清槽写帧、NACK(其它) 零写出、`Unexpected` 忽略、托盘 Toggle 双向、托盘 Quit 先释放、空闲 Quit 不清键、默认态为 `Disconnected`。
  - **两个实测发现（已固化进用例）**：
    1. **`Translator::reset()` 返回的批次自带 `RELEASE_ALL`** → 兑现 `Release` 时 `SendReleaseAll` 与 `ResetTranslator` 各写一次 `AA 07 00 AD`（重复但幂等，无害）；用例 `release_disables_hooks_and_flushes_keys` 断言的就是这个双写序列。
    2. **从 `Capturing` 收到 `HeartbeatTimeout`/`UsbDisconnected` 会产出 4 个 Effect**：`DisableHooks`+`SendReleaseAll`+`StopHeartbeat`+`UpdateTray` —— 恰好填满 `Effects` 的 4 个槽位（阶段 4 定容量 4 的依据），断连时先停钩子再全松，顺序符合「防手机端卡键」红线。
  - 验收：`cargo test -p pc-remote` **19 passed / 0 failed** ✅；`cargo clippy -p pc-remote --all-targets` 零 `pc-remote` 代码级 warning ✅；`cargo build --workspace` ✅；`cargo test --workspace` **258 passed / 0 failed**（8 crate 全绿）✅。
  - 冒烟：`cargo run -p pc-remote` 打印一次最小闭环（`UsbConnected`→`beat start`+托盘 Idle；`Capture`→`hooks on`+托盘 Capturing；`Release`→`hooks off`+写 `AA 07 00 AD`×2+托盘 Released；`Quit`→`outcome = Quit`）。

---

## 7.5 串口链路线程：枚举 / 打开 / 读 / PING-PONG / 心跳 / 重连 → `AppEvent`

- **目标**：把阶段 5 的 `filter` / `link` / `heartbeat` / `reconnect` / `port` 五个模块接成一条**常驻链路线程**，并把上行字节与断线重连翻译成 7.4 的 `AppEvent`。
- **操作**（`src/serial_worker.rs`）：
  1. **所有权模型**（对应 7.0 决策 6）：串口线程负责「检测 + 打开 + 重连」；`port::open_target(port::DEFAULT_BAUD, Some(filter::PID_ESP32C3_USB))` 成功后，**把 `Box<dyn SerialPort>` 通过 channel 交给主线程**（`AppEvent::PortOpened(Box<dyn SerialPort>)`），主线程放入 `SerialPortWriter` 长持。串口线程之后**只等「断线通知」**再进入重连循环。
     - ⚠️ **禁止 `try_clone()`**：Windows 上等于再 `CreateFile` 一次，本环境会**再复位一次 ESP32-C3**（phase6 §6.10.2）。写与读共用主线程持有的那一个句柄。
     - ⚠️ **禁止频繁 open/close**：只在「尚未连接」或「已确认断线」时打开。
  2. **读循环（主线程侧，非阻塞）**：每轮主循环先 `port.bytes_to_read()`，>0 才 `SerialPortWriter::read(&mut buf)`；读到字节 → `com_link.feed(&buf[..n])` → 逐个 `LinkEvent` 转 `AppEvent::Link` 投给自己（或直接调 `runtime.handle`）。
     - 短超时（`port::READ_TIMEOUT_MS = 50`）仅作兜底，正常路径靠 `bytes_to_read()` 避免 50ms 阻塞主循环。
  3. **心跳（主线程侧）**：`now = start.elapsed().as_millis()`；`hb.should_ping(now)` → `write_frame(&ping())`；`hb.tick(now) == Some(())` → 投 `AppEvent::HeartbeatTimeout`。PONG 回来 → `hb.on_pong(now)`（在 `Link(BleLink)` 分支里一并处理）。
  4. **重连（串口线程侧）**：`ReconnectPolicy::new(max_retries, retry_delay_ms)`；打开失败 → `on_error(now)`；成功 → `on_connected()` 并移交句柄；连续失败超上限 → 保持 `Disconnected`，投一次 `UsbDisconnected`，等「端口重现」（`on_port_seen`）再给机会。
     - 端口重现检测：串口线程在退避期间周期性 `serialport::available_ports()` + `filter::find_target_ports` 探测（**只枚举不打开**，枚举不会复位设备）。
- **单元测试清单**：`Runtime` 侧的事件映射已在 7.4 覆盖；本步补 ≥3 条针对「端口事件 → `AppEvent`」的纯映射测试（如 `PortOpened`→`UsbConnected`、`IoError 累计超限`→`UsbDisconnected`）。真实插拔留手动。
- **验收（手动）**：
  ```bash
  # 先关 idf.py monitor（COM3 独占）
  cargo run -p pc-remote            # 7.6 完成后即可跑；本步可先用 7.5 的临时 harness
  # ① 启动 → 日志 "opened COM3 (baud 460800)"，托盘 tooltip 变「已连接 · 空闲」
  # ② 拔 USB → 状态回 Disconnected，tooltip 变「未连接设备」，串口线程进入退避
  # ③ 插回 USB → 自动重连成功，回到 ConnectedIdle（无需重启程序）
  ```
- **前置**：7.4、阶段 5（`serial-com` 五模块全绿）。
- **风险**：
  - ⚠️ **本环境每次 open/close COM3 都会复位 ESP32-C3 并断 BLE**——这是阶段 7 最大的环境陷阱。任何「探活式」反复开关的设计都会让 BLE 永远连不上。**长持句柄**是唯一可行解。
  - ⚠️ 拔线后 `read` 会立刻返回 `Err`（`TimedOut` 之外还有 `BrokenPipe` 之类）——要区分「超时无数据」与「真断线」：前者忽略，后者才触发重连。
  - 重连成功后**必须重新等 BLE 连接**（手机端重连需要几秒）；期间发键鼠帧会被固件 `dropped ... not connected` 丢弃，属预期，不要误判为缺陷。可用 `firmware/wait_ble.py` 的判据（PONG `status == 0x03`）确认。
- **状态**：✅ **已完成（2026-10-29，代码 + 单测）**；⏳ **插拔 USB 的真机三项待设备接回后补验**。执行记录：
  - 新增 `pc-remote/src/serial_worker.rs`（约 560 行）+ `pc-remote/examples/serial_smoke.rs`（临时 harness），`lib.rs` 加 `pub mod serial_worker`。
  - **一处与原计划的偏差**：`PortHandover`（`Box<dyn SerialPort>` 句柄）走**独立 channel**（`sync_channel<PortHandover>(1)`），**不**放进 `AppEvent`。理由：句柄不可 `Copy/Debug/PartialEq`，塞进 `AppEvent` 会让 7.4 的 19 条 `FakeHost` 用例失去 `assert_eq!` 能力。断线通知同样走独立的小通道 `sync_channel<PortLost>(1)`。
  - 实装：
    - 纯逻辑 `SerialSupervisor`（包 `ReconnectPolicy`）：`on_opened→UsbConnected`、`on_failure→UsbDisconnected`（**一轮只报一次**，靠 `down_reported` 标志）、`on_port_seen`、`next_step(now)→Step::{Idle,TryOpen,Wait(ms),ScanPorts}`。
    - 纯函数 `is_fatal_io_error(kind)`：`TimedOut/WouldBlock/Interrupted` = 短超时无数据（忽略），其余 = 真断线。
    - 主线程侧 `SerialIo`：长持 `SerialPortWriter` + `ComLink` + 读缓冲；`install/drop_port/has_port`、**非阻塞** `poll_rx()`（先 `bytes_to_read()` >0 才 `read`）、`write_frame→WriteStatus{Ok,NoPort,Lost}`。
    - 心跳：`maybe_ping(rt, io, now)`（到周期发 `PING`，写不出即断线）、`collect_heartbeat(rt, now, out)`（超时投 `HeartbeatTimeout`）。
    - 串口线程 `spawn_serial_worker(cfg, tx_event) -> (SerialWorkerHandle, Receiver<PortHandover>)`：`Idle`（阻塞等 `PortLost`，200ms 粒度看 `stop`）/ `TryOpen` / `Wait`（分段睡，≤200ms 一片，保证退出及时）/ `ScanPorts`（`port::target_present()` **只枚举不开**）；`Drop` = `stop` + `join`。
  - **`serial-com` 顺带补了三个能力**（上层必需，都是加量不改语义）：`PortBox` 类型别名（`Box<dyn SerialPort>`，文档写明 `: Send` 可移交、**禁 `try_clone`**）、`SerialPortWriter::bytes_to_read()`（`serialport::Error` → `io::Error` 转换）、`SerialPortWriter::write_raw()`（返回 IO 结果，供编排层判定断线；`FrameSink::write` 仍吞错误）、`port::target_present()`（只枚举不打开）。
  - 单元测试 **13 条新增**（要求 ≥3），`cargo test -p pc-remote` **32 passed / 0 failed**；`cargo test --workspace` **271 passed / 0 failed**；`cargo clippy -p pc-remote --all-targets` 零 `pc-remote` warning（修掉 1 条 `while_let_loop`）。
  - **真机短跑**（`timeout 14s cargo run -q -p pc-remote --example serial_smoke -- 9`）：**当前系统无任何串口**（`Get-CimInstance Win32_SerialPort` 空 → 板子未接/未枚举），故只验证了「无设备」路径——9 秒内**零误报事件**、状态稳定 `Disconnected`、退出干净（EXIT=0，`Drop` 里 `stop+join` 生效）。
  - ⏳ **待补验三项（设备接回后）**：① 启动 → `opened COM3 (baud 460800)` + `UsbConnected` + 状态 `ConnectedIdle`；② 拔 USB → `rx LOST` → 关句柄 + `UsbDisconnected` → `Disconnected`；③ 插回 → 自动重连回到 `ConnectedIdle`（不重启程序）。
  - ⚠️ **新增观察项（真机确认点）**：`poll_rx` 依赖 `bytes_to_read()` 在 `usbser.sys` 下可靠。若恒为 0，症状是「PING 发出但永不收 PONG → 4s 后心跳超时反复断连」；届时改为直接 `read()` + `READ_TIMEOUT_MS` 调到 1ms 量级（已在代码注释里写明）。

---

## 7.6 主线程事件循环：汇聚 + 兑现 + 托盘刷新 + 优雅退出

- **目标**：写出 `pc-remote` 的主循环——**单一消息循环**（plan 阶段 7 原话）把托盘泵、channel 事件、串口读、心跳 tick 编在同一轮里，并保证退出时干净卸载（先停钩子/热键，再关串口；退出前若仍在捕获必发 `RELEASE_ALL`）。
- **操作**（`src/main.rs`）：
  ```rust
  fn main() -> Result<(), Box<dyn Error>> {
      let (tx, rx) = sync_channel::<AppEvent>(256);
      let capturing = Arc::new(AtomicBool::new(false));     // 给钩子线程读的快照
      let mut tray = tray::Tray::new()?;                    // 必须在主线程（tray-icon 要求）
      let mut runtime = Runtime::new();
      let mut host = RealHost { writer: None, capturing: Arc::clone(&capturing), tray: &mut tray /* … */ };

      // 三条后台：串口链路线程、热键线程（HotkeySet::run）、钩子线程（input_hook::install）
      spawn_serial_worker(tx.clone());
      spawn_hotkey(tx.clone());            // hotkey::HotkeySet::register()?.run(move |ev| tx.send(AppEvent::Hotkey(ev)))
      let _hook_guard = input_hook::install(HookOptions { suppress: true }, Box::new(HookBridge { .. }))?;

      let start = Instant::now();
      loop {
          if quit_flag() { break }
          tray.pump_once();                                  // ① 非阻塞 Win32 泵（托盘需要）
          for a in tray.poll_actions() { runtime.handle(AppEvent::Tray(a), &mut host); }  // ② 托盘动作
          while let Ok(ev) = rx.try_recv() { runtime.handle(ev, &mut host); }             // ③ 汇聚事件
          host.poll_serial(&mut runtime);                    // ④ 串口读（bytes_to_read>0 才读）
          host.poll_heartbeat(&mut runtime, start.elapsed().as_millis());                 // ⑤ 心跳 ping/tick
          sleep(Duration::from_millis(2));                   // ⑥ 控 CPU（≈500Hz 轮询，鼠标手感够）
      }
      // 退出：若仍在捕获 → Release（含 RELEASE_ALL）；再 Drop hook_guard / 关串口 / 释放托盘
  }
  ```
  - `HookBridge::emit_frames` 用 `try_send`：通道满 → 丢帧 + 计数（**绝不在钩子回调里阻塞**）。
  - `Host::set_hooks(on)` 只需更新 `capturing` 原子位（钩子常驻；`EnableHooks/DisableHooks` 在阶段 7 简化为「写帧门控」）。
  - **退出路径**：托盘「退出」→ `Quit`；退出前若 `machine.is_capturing()` 先 `handle(Release)`；然后按 `Drop` 顺序卸载钩子（`HookGuard` 会 `PostThreadMessageW(WM_QUIT)` + join）、注销热键、关串口、释放托盘。
- **单元测试清单**：无自动单测（主循环含 IO）；退出路径的「先 Release 再关串口」可抽成一个纯函数 `shutdown_plan(is_capturing: bool) -> Vec<ShutdownStep>` 并单测 2 条。
- **验收**：`cargo run -p pc-remote` 常驻不崩；托盘图标在；任务管理器里 CPU 占用低（<2%）；点「退出」进程干净结束、托盘图标消失。
- **前置**：7.3、7.4、7.5。
- **风险**：
  - ⚠️ **`sleep(2ms)` 与鼠标手感**：轮询频率决定鼠标帧延迟。2ms 足够；若改成 `sleep(10ms)` 会有可见迟滞。CPU 与手感取平衡，阶段 8 可改事件驱动（用 `MsgWaitForMultipleObjects` 或 `tray-icon` 的 event handler + waker）。
  - ⚠️ **不要在钩子/热键线程里直接调 `runtime.handle`**（那会绕过单一消息循环、引入锁）。一律投事件。
  - **Drop 顺序**：`HookGuard` 的 Drop 会 join 钩子线程；若此时主线程正持有 `tray`（同线程）无冲突，但要确保 `_hook_guard` 在 `tray` 之前 drop 完（Rust 局部变量逆序 drop，注意声明顺序）。
  - 若 `FrameBatch` 未实现 `Clone` → 投事件前需要克隆。先给 `hid-translator` 的 `FrameBatch` 补 `#[derive(Clone, PartialEq, Eq)]`（纯逻辑 crate 改动，改完跑 `cargo test -p hid-translator` 回归 49+ 用例）。
- **状态**：✅ **已完成（2026-10-29，代码 + 单测 + 冒烟）**；⏳ 托盘「退出」的目视验收待人工。执行记录：
  - `pc-remote/src/main.rs` 重写为**真正的主循环**（原 7.4 打印式 `PrintHost` 演示删除）：`RealHost{ io: SerialIo, tray: &mut Tray, capturing: Arc<AtomicBool> }` 实现 `Host`；`pump_tray/poll_tray` 挂在 `RealHost` 上（因为 `tray` 的可变借用被 host 持有，不能在主循环里另取）。
  - 每轮顺序：① `pump_tray()`（非阻塞 `PeekMessageW`）+ `poll_tray()` → `AppEvent::Tray`；② 收句柄移交（`rx_port.try_recv()` → `io.install`）；③ 汇聚后台事件 `rx.try_recv()`；④ `io.poll_rx()`（非阻塞读，`Lost` → 关句柄 + `worker.notify_lost()`）；⑤ `maybe_ping` + `collect_heartbeat`；⑥ 逐个 `rt.handle(ev, &mut host, now)`；`sleep(2ms)`。
  - **断线职责划分沿用 7.5**：主线程只「关句柄 + 通知」，`UsbDisconnected` 由串口线程统一发出。
  - `tray::Error` 补了 `Display` + `std::error::Error`（此前只有 `Debug`），否则 `main() -> Result<(), Box<dyn Error>>` 无法用 `?` 冒泡。`cargo test -p tray` 仍 14 全绿。
  - **优雅退出抽成纯函数**（按要求）：`runtime::ShutdownStep`（7 步）+ `shutdown_plan(is_capturing) -> Vec<ShutdownStep>`，顺序 `ReleaseCapture(条件) → UninstallHooks → UnregisterHotkeys → StopHeartbeat → CloseSerial → HideTray → JoinSerialWorker`；`main` 逐条执行。3 条新增用例（含「关串口必须在隐托盘之前」）。
  - 7.7 的接线位已留好并注释：`capturing: Arc<AtomicBool>` 已由 `Host::set_hooks` 维护（钩子线程只读快照）；`UninstallHooks` / `UnregisterHotkeys` 两个步骤是空 arm，7.7 填 `drop(HookGuard)` 与注销热键。
  - 顺带确认：`FrameBatch` **已经是 `Copy`**（`Encoded` 数组 + len），7.7 投 `AppEvent::Frames(batch)` 无需补 `Clone`——原计划里的那条风险不成立。
  - 验收：`cargo test -p pc-remote` **35 passed**（+3）；`cargo test --workspace` **274 passed / 0 failed**；`cargo clippy -p pc-remote --all-targets` 零 `pc-remote` warning。
  - **冒烟**：`cargo run -p pc-remote -- --secs 8/22/30` 三次均 `EXIT=0`，输出 `托盘已创建` → 8/22/30 秒后自动走 `shutdown_plan` → `beat stop` → `已退出`，未崩、未挂住。
  - **CPU 采样**（debug 构建、无设备）：`Get-Process` 6 秒窗口内增量约 **0.125s ≈ 2% 单核**；release 构建应更低，7.8 再复核（阶段 8 可改事件驱动）。
  - ⏳ **待人工目视**：托盘图标是否可见（可能被折叠）、右键「退出」是否让进程干净退出且图标消失。（当前无串口设备，状态恒 `Disconnected`，接管/释放路径要等 7.7 + 设备。）

---

## 7.7 钩子 / 热键接线（`HookSink` + `HotkeySet`）+ `pc-remote.exe` 端到端

- **目标**：把阶段 6 的两个 Windows 捕获 crate 正式接进 `pc-remote`，跑 plan 阶段 7 的完整端到端验收：托盘常驻、`K` 接管、`Q` 释放、BLE 保持、再 `K` **免重配对**。
- **操作**：
  1. `HookBridge` 实现 `input_hook::HookSink`（`Send`，装钩时 `Box<dyn HookSink + Send>`）：
     - `is_capturing()` → `self.capturing.load(Relaxed)`（原子快照，无锁）
     - `emit_frames(&batch)` → `let _ = self.tx.try_send(AppEvent::Frames(batch.clone()))`
     - `signal(ev)` → `let _ = self.tx.try_send(AppEvent::Hotkey(ev))`（K/Q 双保险：钩子内 + `RegisterHotKey`）
  2. `hotkey` 线程：`HotkeySet::register()?` 后 `run(move |ev| { let _ = tx.send(AppEvent::Hotkey(ev)); })`（`run` 是阻塞消息泵，必须独立线程）。
  3. 装钩用 `HookOptions { suppress: true }`（正式版：捕获态 PC 不吃输入）。调试时可用 `--no-suppress` 开关临时关屏蔽（对应阶段 6 的两条验收路径，便于对比排查）。
  4. 端到端跑法：
     ```bash
     # 前置：① 关 idf.py monitor  ② 手机已配对 PC-BT-Remote（重烧固件后需「取消配对→重配」）
     cargo run -p pc-remote
     # ① 托盘出现 + tooltip「已连接 · 空闲」
     # ② Ctrl+Alt+Shift+K → tooltip「已接管手机」；PC 打字/动鼠标 → 手机同步，PC 自身不响应
     # ③ Ctrl+Alt+Shift+Q → tooltip「已释放 · BLE 保持」；PC 恢复响应
     # ④ 再按 Ctrl+Alt+Shift+K → 重新接管（无需手机端任何操作，免重配对）
     # ⑤ 托盘菜单「接管手机 / 释放控制」与热键等效；双击图标切换
     # ⑥ 托盘「退出」→ 进程干净退出
     ```
  5. **闭合阶段 6 遗留观察项**：组合键帧流未见 Alt（`mod=0x04`）的 down/up 帧——本步用 `firmware/serial_capture.py` 或设备日志确认 `Ctrl+Alt+Shift+K` 是否真的发出三段修饰键帧；若确认缺失，检查 `WM_SYSKEYDOWN/UP` 分支（Alt 组合在 Windows 走 `WM_SYSKEY*`）是否漏处理，必要时在 `input-hook/src/hook.rs` 的 wparam 判定里补上 `0x104/0x105`。
- **单元测试清单**：无自动单测（端到端人工）；接线相关的纯映射已在 7.2/7.4 覆盖。
- **验收（阶段 7 判定·核心）**：

  | 项 | 标准 |
  | --- | --- |
  | 托盘常驻 | 图标可见、tooltip 随状态变化、菜单四项齐全 |
  | K 接管 | `Ctrl+Alt+Shift+K` → Capturing；PC 输入转发到手机、PC 自身不响应 |
  | Q 释放 | `Ctrl+Alt+Shift+Q` → Released；PC 恢复响应；手机端无残留按键 |
  | BLE 保持 | 释放期间 PONG `status` 仍含 connected（=0x01/0x03），未断开 |
  | 再 K 免重配对 | 释放后直接按 K 重新接管，**手机端无需任何操作** |
  | 托盘等效 | 菜单「接管/释放」与双击切换，行为与热键一致 |
  | 干净退出 | 「退出」后进程结束、图标消失、无钩子残留 |

- **前置**：7.3、7.4、7.5、7.6。
- **风险**：
  - ⚠️ **`Machine::default()` 起始是 `Disconnected`**（阶段 6 缺陷 1 的血泪教训）：必须等串口线程投来 `UsbConnected` 且状态进 `ConnectedIdle` 后，K 才有效。若端到端发现「按 K 无反应」，第一怀疑对象就是这里——先查 tooltip 是否停在「未连接设备」。
  - ⚠️ **手机未配对 → 一切静默**：PONG `status=0x00` 时固件丢弃所有键鼠帧。端到端前用 `firmware/wait_ble.py` 确认 `status=0x03`。重烧固件后手机必须「取消配对→重新配对」。
  - ⚠️ **软件模拟输入无效**：LL 钩子忽略 `LLKHF_INJECTED`/`LLMHF_INJECTED`，验收必须**物理按键**。
  - 若鼠标移动在手机上很跳：检查 `SyncSender` 是否丢帧（通道满计数），必要时加大容量或在钩子侧合并位移（阶段 8 优化项）。
- **状态**：✅ **代码 + 单元回归 + 无硬件冒烟 ✅（2026-10-31）+ 真机复测绿（2026-10-31）**；K/Q 物理键（真人按键）+ 手机 BLE 同步（PONG `status=0x03`）均已复测通过；托盘图标目视 + 30min 长稳均已通过（2026-11-01），阶段 7 人工收尾完成。
- **已落地（2026-10-31）**：
  - 新增 `pc-remote/src/hooks.rs`：`HookBridge`（实现 `input_hook::HookSink`，`is_capturing` 读 `Arc<AtomicBool>` 快照、`emit_frames`/`signal` 用 `try_send` 投 `AppEvent`，**零锁零 IO**）+ `HotkeyHandle`（独立线程跑 `RegisterHotKey` 消息泵，`WM_HOTKEY`→`AppEvent::Hotkey`；Drop 投 `WM_QUIT`+join 干净注销）。
  - `pc-remote/src/main.rs`：装 LL 钩子（`HookOptions{suppress}`）+ 热键线程；`capturing` 原子位在主线程 `RealHost::set_hooks` 与钩子间共享；退出计划 `UninstallHooks`→`take(HookGuard)`、`UnregisterHotkeys`→`take(HotkeyHandle)` 干净卸载。
  - 新增 `--no-suppress` 开关（默认 `suppress=true` 产品屏蔽行为；按 spec 两阶段验收时加 `--no-suppress` 先验转发）。
  - 3 条 bin 内集成测试锁死「钩子信号→主循环→迁移→转发」胶水路径（`signal_capture_transitions_to_capturing` / `signal_release_returns_to_released` / `emit_frames_forwarded_only_when_capturing`），无需硬件即可回归。
  - 验收数据：`cargo test --workspace` **277 passed / 0 failed**；`cargo test -p pc-remote` **38 passed**（原 35 + 新增 3）；clippy 零新增 warning；`cargo build --workspace` 通过。
  - **无硬件冒烟**（板子已接，COM3 打开）：托盘创建✓、钩子安装✓、热键注册✓、`opened COM3 (baud 460800)`✓、`UsbConnected`→心跳启动✓、PONG 循环正常✓、到点走 `shutdown_plan` 干净退出✓（EXIT=0）。
  - **阶段 6 遗留 Alt(`mod=0x04`) 帧观察项（代码层闭合）**：钩子已正确处理 `WM_SYSKEYDOWN/UP`(0x104/0x105)，**捕获态**下单独的 Alt 键会经 `classify→Block→translate` 产出 modifier 帧（`mod=0x04`）；而触发组合键本身处于**非捕获态**，修饰键走 `PassThrough` 不转发（符合「触发键不落到手机」预期）。故该观察项在代码层已解释清楚，待人工用 `firmware/serial_capture.py` 复验。
  - **观察项（不修，记录）**：固件在 BLE 未连时约每 0.83s（12 帧/10s）自发广播状态帧，频率高于本机 2s 的 PING；链路健康、无害，仅调试日志偏密，列为阶段 8 打磨（日志分级）。

---

## 7.8 全量 `build` / `clippy` / `tree` / `test` 收口 + `--release` + 阶段判定

- **目标**：收口——workspace 全量编译通过、依赖方向复核（无环、`tray` 不意外引 `serial-com`）、零新增 clippy 警告、`cargo test --workspace` 全绿，并产出 `target/release/pc-remote.exe` 可分发运行（签名留阶段 8）。
- **操作**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo build --workspace --all-targets
  cargo test --workspace                      # 全绿，0 failed
  cargo clippy --workspace --all-targets      # 零新增代码级 warning
  cargo tree -p tray                          # 仅 state-machine + tray-icon
  cargo tree -p pc-remote                     # 含全部 7 个子 crate，无环
  cargo build --release -p pc-remote          # 产出 target/release/pc-remote.exe
  ```
- **验收（阶段 7 判定）**：

  | 项 | 标准 |
  | --- | --- |
  | 编译 | `cargo build --workspace --all-targets` 通过；`--release` 产出 `pc-remote.exe` |
  | 纯逻辑 | `cargo test -p tray`（≥8）与 `cargo test -p pc-remote`（≥12）全绿；`cargo test --workspace` 0 failed |
  | 零意外依赖 | `cargo tree -p tray` 不含 `serial-com`/`input-hook`/`hid-translator`；`pc-remote` 是唯一汇聚者 |
  | clippy | `--workspace --all-targets` 零**新增**代码级 warning（阶段 3/5 残留 4 条既有 warning 不算） |
  | 端到端 | 7.7 七条验收全过（托盘常驻 / K 接管 / Q 释放 / BLE 保持 / 再 K 免重配对 / 托盘等效 / 干净退出） |
  | 文档 | 本文各步「状态」全部打勾；阶段 7 结论写入 `docs/phase7.md` §7.9 与工作区记忆 |

- **前置**：7.1–7.7 全部完成。
- **风险**：
  - `tray-icon` / `muda` 会引入较多传递依赖，`--release` 首次编译较慢（数分钟），**后台跑**。
  - `cargo test --workspace` 里 `input-hook`/`hotkey`/`tray`/`pc-remote` 的 Windows 绑定部分在非 Windows 下会被 `#[cfg(windows)]` 跳过——本工作区是 Windows，全量可跑；但要注意**纯逻辑测试不得被 `cfg(windows)` 包住**，否则未来 CI 迁移会静默丢用例。
  - `--release` 产物依赖 `assets/tray.ico` 的**编译期绝对路径**（7.1 决策）。分发到别的机器前必须由阶段 8 解决（内嵌或随附）。
- **状态**：✅ **收口完成（2026-10-31）**。
- **已落地（2026-10-31）**：
  - `cargo build --workspace --all-targets` 通过（exit 0）；`cargo build --release -p pc-remote` 通过，产出 **`target/release/pc-remote.exe`（654 KB）**，release 冒烟 `--secs 6` 干净退出（EXIT=0）。
  - `cargo test --workspace` **277 passed / 0 failed**（serial-protocol 49 / hid-translator 49 / state-machine 37 / serial-com 48 / input-hook 24 / hotkey 3 / tray 14 / pc-remote 38，外加若干 0 用例的 bin/examples）✅。
  - `cargo clippy --workspace --all-targets` **零新增代码级 warning**：唯一出现的 4 条 warning 全部在 `serial-protocol`(lib test) 的 `contains()→iter().any()`，属阶段 3/5 既有残留（§7.8 验收明确「不算」）；本阶段修改的 `tray`/`pc-remote`/`serial-com` 等 crate 零 warning。
  - 依赖方向复核（红线）：`cargo tree -p tray` = `state-machine` + `tray-icon` + `windows`（**无** `serial-com`/`input-hook`/`hid-translator`，红线 1 守住）；`cargo tree -p pc-remote` = 7 个子 crate（`hid-translator`/`hotkey`/`input-hook`/`serial-com`/`serial-protocol`/`state-machine`/`tray`）+ `windows`，**无环、`pc-remote` 是唯一汇聚者**。
  - **CPU 复核（release）**：进程常驻 6s 累计 CPU 仅 ≈0.094s（≈1.5% 单核），低于 debug 的 ≈2%（7.6 数据），印证「release 构建应更低」的判断。
  - **阶段 7 判定**：编译 / 纯逻辑测试 / 零意外依赖 / clippy 四项硬性收口标准全部达成；端到端七条验收中六项已在 7.3/7.4/7.6/7.7 的进程内或逻辑层固化，仅剩「K/Q 物理键 + 手机 BLE 同步」待人工（§7.9 ①/② 已标注 ⏳）。代码层面阶段 7 视为**可交付收口**，余下为真机目视与人工按键验收。

---

## 7.9 真机验收记录（执行于 2026-10-31，部分）

> 格式沿用 `docs/phase6.md` §6.9/§6.10。

### ① 前置环境表

| 项 | 状态 |
| --- | --- |
| 系统串口 | `COM3`（板子已接，vid_303A pid_1001）✅ `opened COM3 (baud 460800)` |
| 手机配对 `PC-BT-Remote` | ✅ **已配对并连接**（复测 PONG `status=0x03`，`Link(BleLink c=true e=true)` 持续）—— K/Q 转发前置条件满足 |
| `idf.py monitor` 占用 | 已关闭（COM3 独占）✅ |
| 固件 | 阶段 6 后未重烧，无需「取消配对→重配」 |

### ② 逐条验收结果表

| 项 | 标准 | 本次结果 |
| --- | --- | --- |
| 托盘常驻 | 图标可见、tooltip 随状态变化、菜单四项齐全 | ✅ **目视通过**（2026-11-01）：右下角图标可见（含 `^` 折叠区）；右键菜单六行结构（接管/释放/分隔/状态灰/分隔/退出）齐全、可点切换；四态 tooltip 轮转已在 `show_tray` 进程内验证 |
| 钩子/热键接线 | LL 钩子 + 全局热键接入主循环 | ✅ 进程内验证：`钩子已安装` + `热键已注册`（K/Q 双保险），`cargo test` 3 条胶水回归全过 |
| COM 打开 / 心跳 | `opened COM3` + PONG 循环 | ✅ `opened COM3 (baud 460800)` + `UsbConnected`→`beat start` + 持续 PONG |
| K 接管 | `Ctrl+Alt+Shift+K` → Capturing，PC 输入转发手机、PC 自身不响应 | ✅ **复测通过**（新 release：按 K / 右键「接管手机」进 Capturing，打字持续 `Frames(1)`，手机键盘输出正常；捕获期 PC 本地输入被屏蔽） |
| Q 释放 | `Ctrl+Alt+Shift+Q` → Released，PC 恢复响应，手机无残留 | ✅ **复测通过**（按 Q 回 Released；退出后本地打字正常＝钩子干净卸载，非泄漏；释放瞬间 `q` 按 plan §3.4 故意透传 PC） |
| BLE 保持 | 释放期间 PONG `status` 仍含 connected，未断开 | ✅ 逻辑层固化（`released_keeps_ble_link` / `re_capture_needs_no_repairing` 单测）；真机待复验 |
| 再 K 免重配对 | 释放后直接按 K 重新接管，手机无需操作 | ✅ 逻辑层固化；真机待复验 |
| 托盘等效 | 菜单「接管/释放」与双击切换，行为一致 | ✅ **目视通过**（2026-11-01）：`show_tray` 右键点三项出 `>>> Capture/Release/Quit`、双击图标按态折叠出 `>>> Capture/Release`、点「退出」`>>> Quit` 后干净退出，菜单与双击路径均已在真机验证 |
| 干净退出 | 「退出」后进程结束、图标消失、无钩子残留 | ✅ 进程内验证：到点走 `shutdown_plan`（Release→卸钩子→注销热键→停心跳→关串口→隐托盘→join），EXIT=0 |
| 30 分钟长稳 | 常驻 30min 不崩、链路持续、无数据丢失、退出干净 | ✅ **崩溃/链路/丢帧/退出 已通过（2026-11-01，日志 7837 行）**：零 `panic`/`error`/`HeartbeatTimeout`/`Disconnected`；`Link(BleLink)` 全程持续（1592 行，三时段 385/735/472，末行仍 `c=true e=true`）；退出 `state=Released frames=4655 lost_writes=0 dropped=0`；K/Q 共 5/7 次循环。⚠️ **内存/CPU 当时未在 Task Manager 采到**（误把进程名当 `pc-bt-remote`，实际是 `pc-remote.exe`，且测试已退出进程不在）；已给 `pc-remote/src/main.rs` 加每 60s `[STAT]` 自报 `rss/cpu`（2026-11-01，需 `Win32_System_ProcessStatus`），重编 release 后复跑一次即可在日志内闭环内存/CPU，免 Task Manager |

### ③ 暴露的缺陷与修复

- **无新增代码缺陷**。唯一一次编译错误：`input_hook::Error` 未实现 `std::error::Error`，已在 `main` 用 `map_err(|e| format!("{e:?}"))` 转字符串（子 crate 未改，避免扩散）。
- 测试一度失败：断言里 `rx.try_recv()` 抢消费了事件导致 `drain` 拿不到 —— 改成先取出事件再喂 `Runtime`，非代码缺陷，仅测试写法。
- **🔴 真机验收暴露的致命缺陷（2026-10-31，已修复）**：`HeartbeatTimeout ≡ UsbDisconnected`（`state-machine.rs:199`）会把 `Capturing` 静默打到 `Disconnected`，而 `Event::Capture` 从 `Disconnected` 是 no-op（`state-machine.rs:221`）→ **捕获被心跳误报腰斩且再按 K 也救不回来**。触发场景：手机一连上，固件在 BLE 连接握手期暂停状态广播 / 不回 PC 的 PING，导致 4 秒空窗 `HeartbeatTimeout` 误发。现象完全匹配用户报告：写了 312 帧却手机无输出、`is_capturing()` 变 false 后帧被静默丢弃、再按 K 无效。**修复**（`pc-remote/src/main.rs` 主循环）：串口句柄仍存活时**忽略** `HeartbeatTimeout`（真断连由 `poll_rx` 返回 `Lost` → 关句柄 + `notify_lost` → 串口线程发 `UsbDisconnected` 兜底，路径健全）。状态机 / `runtime` 不变，既有单测全绿（38 passed），clippy 零新增。日志同步压缩为 `Link(BleLink c=.. e=..)` / `Frames(n)` 实时可读（原先每帧打印整个 `FrameBatch` 巨行，既刷屏又可能让终端缓冲异常）。

### ④ 观察项（不修但记录）

1. **固件状态帧频率**：BLE 未连时约每 0.83s（10s 内 12 帧）自发广播 PONG，高于本机 2s 的 PING 周期；链路健康、无害，但调试日志偏密 → 阶段 8 做日志分级。
2. **阶段 6 遗留 Alt(`mod=0x04`) 帧**：代码层已确认钩子正确处理 `WM_SYSKEYDOWN/UP`(0x104/0x105)，捕获态下单独 Alt 键会产出 modifier 帧；触发组合键本身在非捕获态不转发（预期）。仍建议人工用 `firmware/serial_capture.py` 抓一帧确认。
3. **Alt 组合在捕获态的修饰键帧**：需真机按 `Ctrl+Alt+Shift+某键` 且手机已连，观察串口帧的 modifier 字节是否含 `0x04`。

### ⑤ 阶段结论

**7.7 代码层完成**：钩子/热键接线、退出卸载、单元回归、无硬件冒烟全绿；`--no-suppress` 开关便于两阶段验收。
**真机复测通过（2026-10-31，新 release）**：手机已配对 `PC-BT-Remote`（PONG `status=0x03`）；物理按 K/Q 验接管/释放/再接管全部正常，556 帧转发、`state=Released` 干净退出，确认 7.31 致命 bug 已修复。「退出后本地打字出现在终端」经核对为钩子卸载后的预期行为（非泄漏）。
**人工目视全部通过（2026-11-01）**：① 托盘图标目视 ✅（`show_tray` 右下角图标可见、右键六行菜单可点切换、菜单/双击动作均出对应 `>>> X`）。② **30 分钟长跑稳定性**：崩溃/链路/丢帧/退出已由日志 7837 行闭环 ✅；内存/CPU 因 Task Manager 进程名找错未采到，已加 `[STAT]` 自报（main.rs，2026-11-01），待带新 release 复跑一次在日志内收口。
`NACK(KBD_FULL)` 真触发留阶段 8 联调；30 分钟长稳除「内存/CPU 日志内自报」复跑外已基本闭环（2026-11-01）。

---

## 7.8 收口结果（执行于 2026-10-31）

### ① 收口四表

| 收口项 | 命令 | 结果 |
| --- | --- | --- |
| 编译 | `cargo build --workspace --all-targets` | ✅ exit 0 |
| 测试 | `cargo test --workspace` | ✅ **277 passed / 0 failed** |
| clippy | `cargo clippy --workspace --all-targets` | ✅ **零新增**代码级 warning（仅 `serial-protocol` 既存 4 条 `contains()→iter().any()`，§7.8 验收明确「不算」） |
| 依赖方向 | `cargo tree -p tray` / `-p pc-remote` | ✅ `tray` 仅 `state-machine`+`tray-icon`+`windows`；`pc-remote` 为唯一汇聚者（7 子 crate + windows），无环 |
| release | `cargo build --release -p pc-remote` | ✅ 产出 `target/release/pc-remote.exe`（654 KB），release 冒烟 `--secs 6` 干净退出 EXIT=0 |

### ② 各 crate 用例数（workspace 合计 277）

`serial-protocol`49 / `hid-translator`49 / `state-machine`37 / `serial-com`48 / `input-hook`24 / `hotkey`3 / `tray`14 / `pc-remote`38。

### ③ 阶段 7 总判定

- 硬性收口标准（编译 / 纯逻辑测试 / 零意外依赖 / clippy）**全部达成**。
- 端到端七条验收中，**六项**（托盘常驻·进程内、钩子/热键接线、COM/心跳、BLE 保持逻辑、再 K 免重配对逻辑、干净退出）已在 7.3/7.4/7.6/7.7 固化；仅 **K/Q 物理键 + 手机 BLE 同步**待人工（§7.9 ①/② 标 ⏳）。
- CPU 复核：release 常驻 ≈1.5% 单核 < debug ≈2%。
- **代码层面阶段 7 视为可交付收口**；余下为真机目视与人工按键验收，不阻塞阶段 8 启动。

### ④ 遗留尾巴（移交阶段 8）

1. `--release` 产物依赖 `assets/tray.ico` 编译期绝对路径 → 单文件分发需内嵌图标（阶段 8）。
2. 调试日志偏密（固件 0.83s 自发广播 PONG）→ 日志分级（阶段 8）。
3. `serial-protocol` 4 条 clippy `contains()` 既存 warning（非阻塞，可顺手清）。
4. 真机：手机配对后 K/Q 物理键转发、`NACK(KBD_FULL)` 真触发、30 分钟长跑稳定性。
5. 代码签名（plan 阶段 8）。

---

## 附 1：线程模型与消息循环参考（阶段 7 用）

| 线程 | 职责 | 消息泵 | 持有的东西 |
| --- | --- | --- | --- |
| **主线程** | 事件循环：托盘泵 + channel 排空 + 串口读 + 心跳 + 退出 | `tray.pump_once()`（`PeekMessageW`，非阻塞） | `Tray`、`Machine`、`Translator`、`Heartbeat`、`SerialPortWriter`（唯一写者）、`ComLink` |
| **钩子线程** | LL 键盘/鼠标钩子（`input_hook::install` 内部创建） | `GetMessageW`（阶段 6 已实现） | `HookOptions`、`Translator`（本地翻译）、`HookBridge`（原子位 + `SyncSender`） |
| **热键线程** | `HotkeySet::run`（`RegisterHotKey` 的 `WM_HOTKEY`） | `GetMessageW`（`hotkey` 已实现） | `SyncSender` |
| **串口线程** | 枚举 / 打开 / 重连探测（**不持句柄做 IO**） | 无（sleep 退避轮询） | `ReconnectPolicy`、`SyncSender` |

**事件流**：
```
钩子线程 ──Frames / Hotkey──┐
热键线程 ──Hotkey───────────┤
串口线程 ──UsbConnected / UsbDisconnected──┼→ SyncSender(256) → 主线程 rx.try_recv()
主线程自身 ──Link(PONG/NACK) / HeartbeatTimeout / Tray(action) / Quit──┘
                                          │
                                    Runtime::handle → Effects → Host（写串口 / 更新原子位 / 刷新托盘）
```

**关键约束**：
1. 钩子回调里**只有 `load(Relaxed)` 与 `try_send`**——无锁、无 IO、无阻塞。
2. `tray-icon` 的 `TrayIcon` 必须与事件循环**同线程** → 主线程创建。
3. COM3 句柄**唯一且长持**（`try_clone` 与反复 open/close 都会复位 ESP32-C3）。
4. `Machine` 单线程持有；钩子侧只读 `Arc<AtomicBool>` 镜像。

---

## 附 2：阶段 7 依赖图与红线

```
serial-protocol  (零依赖，帧 encode/decode 单一事实来源)
      ▲      ▲       ▲
      │      │       │
hid-translator  state-machine        ← 纯逻辑（阶段 4 已绿）
      ▲          ▲   ▲
      │          │   └───────────┐
input-hook ──────┘               │   ← 阶段 6 Windows 绑定
 (捕获+分类+翻译)   hotkey ───────┤   (RegisterHotKey)
      ▲                          │
      └──────────┐               │
                 │          tray ─┘   ← 本阶段新建（只依赖 state-machine + tray-icon + windows）
   serial-com ───┤
 (COM I/O + 心跳 + 重连，阶段 5)
                 ▲
                 │
             pc-remote (bin)  ← 本阶段新建，唯一汇聚者 → pc-remote.exe
```

**红线（务必守住）**：
1. `tray` **只依赖 `state-machine` + `tray-icon` + `windows`**（`windows` 仅用于 `pump_once` 的非阻塞消息泵，特性列表与 `input-hook` 一致）；不引 `serial-com` / `input-hook` / `hid-translator`（plan §5.1）。`lib.rs` 纯逻辑层不得出现 `tray-icon` / `windows` 类型，真实菜单与消息泵只在 `#[cfg(windows)]` 的 `win.rs`。
2. 菜单 id 字符串以 7.2 的 `MENU_ID_*` 常量为**单一事实来源**，`win.rs` 建菜单必须引用常量。
3. `input-hook` / `hotkey` **仍不得依赖 `serial-com`**（阶段 6 红线延续）：接线只经 `HookSink` + `SyncSender`。
4. 钩子回调**无锁无 IO**；`is_capturing()` 走 `Arc<AtomicBool>`，`emit_frames` 走 `try_send`。
5. `Machine` / `Translator` / `SerialPortWriter` **只在主线程**；`Runtime` 的 `Host` 不得引入 `SerialPortWriter` 类型（保持可注入测试）。
6. `Heartbeat` / `ReconnectPolicy` 的时间**由外部注入 `now`**，编排层不直接调 `Instant::now()` 喂给纯逻辑以外的部分。
7. 退出前若处于 `Capturing` 必发 `Event::Release`（含 `RELEASE_ALL` + `Translator::reset()` 帧写出），防手机端卡键。

---

## 附 3：与计划书其它阶段的衔接

- **阶段 4（`hid-translator` / `state-machine`）**：本阶段是它们的**最终消费者**。`pc-remote` 的 `Runtime` 持有 `Machine` 与 `Translator`，把 `Event` 喂进去、把 `Effects` 逐个兑现。阶段 4 的 `Effects` 容量 4、BLE 独立字段、`released_keeps_ble_link` / `re_capture_needs_no_repairing` 两条 ⭐ 用例，正是 plan 阶段 7「BLE 保持 / 再 K 免重配对」验收的逻辑根基。
- **阶段 5（`serial-com`）**：`filter::PID_ESP32C3_USB` + `port::open_target` + `link::ComLink` + `heartbeat::Heartbeat` + `reconnect::ReconnectPolicy` 在 7.5 全部接线；phase5 明确留给编排层的 `NACK(KBD_FULL)` 处理在 7.4 落地。
- **阶段 6（`input-hook` / `hotkey`）**：7.7 是阶段 6 §6.7 联合 harness 的正式版。升级点有三：① 钩子直写串口 → 改投事件、主线程写；② `Arc<Mutex<Shared>>` → `Arc<AtomicBool>` 快照（免锁）；③ harness 手动喂 `UsbConnected` → 编排层由串口线程真实事件驱动。
- **阶段 8（健壮性 & 收尾）**：本阶段留下的三个明确尾巴 —— ① 图标资源内嵌（现为 `CARGO_MANIFEST_DIR` 编译期路径）；② 配置文件（COM 白名单 / 热键组合 / `suppress` / `move_scale` / 开机自启）；③ 代码签名（避免系统拦截全局钩子）。另有 7.9 的长跑稳定性与 `enable_consumer`（需改固件 Report Map + `MAX_RPTS=4` + 手机重配对）。
- **2.6 / 3.8 遗留手机侧验收**：与阶段 7–8 一并闭环；PONG `status` 字节（0x03 = 已连已加密）是客观判据，已在 7.7 验收表使用。

---

## 附 4：本机环境备忘（阶段 7）

| 项目 | 值 |
| --- | --- |
| Rust 工具链 | cargo / rustc **1.99.1**（stable） |
| Rust 工作区 | `C:\Users\rachuawei\WorkBuddy\zkey\pc-app`（8 crate，resolver=2） |
| 已锁依赖 | `serialport 4.7`（阶段 5）、`windows 0.58`（阶段 6，`tray` 复用同款特性列表）、`tray-icon 0.26`（阶段 7.1，解析为 **0.26.1**，菜单为 `muda 0.21.2`） |
| 目标设备 | ESP32-C3 原生 USB Serial/JTAG：`VID_303A` / `PID_1001` / `COM3`，`DEFAULT_BAUD=460800` |
| 在板固件 | `hid_keyboard.bin = 0x7fb90`（6.9 修复后）；设备名 `PC-BT-Remote` |
| 图标资源 | `src/zkey-tray-icon.ico`（29 KB）/ `.png`，建议复制到 `pc-app/tray/assets/` |
| 已就绪 crate | `serial-protocol`(49) / `hid-translator`(49) / `state-machine`(37) / `serial-com`(48) / `input-hook`(24，纯逻辑 classify) / `hotkey`(3) / `tray`(14) / `pc-remote`(35：runtime 22 + serial_worker 13)；`cargo test --workspace` **274 passed / 0 failed**（2026-10-29，7.6 后） |
| 待实现 | `tray`（7.1–7.3 已完成）、`pc-remote`（7.4 内核 + 7.5 串口链路 + 7.6 主循环已就绪，**钩子/热键接线待 7.7**） |
| 关键约束 | ① 跑程序前先关 `idf.py monitor`（COM3 独占）；② **串口长持**，开→关会复位 C3 并断 BLE；③ 重烧固件后手机需「取消配对→重配」；④ LL 钩子忽略注入事件，验收须物理按键；⑤ `Ctrl+Alt+Del` 系统保留不可拦截 |

**必须记住的约定：**
1. 单一消息循环 + 单一写者：`Machine` / `Translator` / `SerialPortWriter` 只在主线程；其余线程只投 `AppEvent`。
2. 钩子回调无锁无 IO：`Arc<AtomicBool>` + `try_send`。
3. `tray` 只依赖 `state-machine` + `tray-icon`；菜单 id 走常量；`TrayIcon` 必须在有事件循环的线程创建。
4. COM3 句柄唯一且长持，`try_clone` 与反复开关都会复位设备。
5. 释放/退出前必发 `RELEASE_ALL` + `Translator::reset()` 产出的帧，防手机端卡键。
6. `Machine::default()` 起始 `Disconnected`——按 K 无效时先查是否已收到 `UsbConnected`。
