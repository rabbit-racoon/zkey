# zkey 脚本化键鼠回放 —— 可行性评估（阶段 9 预研）

> 日期：2026-11-11　状态：**评估稿，未实施**。
> 需求原话：「zkey 可添加脚本，热键或菜单开启后，可按脚本执行键鼠操作」。
> 语义（2026-11-11 已拍板确认）：脚本经现有 `PC → USB CDC → ESP32-C3 → BLE HID` 链路，在**手机端**回放键鼠动作；不是 PC 本机自动化。热键**可自定义**（脚本文件自带声明），媒体键固件改造暂不做。详见 §9 决策记录、§10 专题解释。
> 结论基于当前代码实读（`pc-app` 8 crate + `firmware/hid_keyboard/main`），不依赖推测。

---

## 0. 结论摘要

**可行，且是低侵入改动：固件零改动、串口协议零改动、状态机零改动。**

关键判断：脚本不需要成为新的「输入设备」，只需要成为**第二条帧生产者**。现有链路已经把「帧批次 → 唯一主循环 → Capturing 门控 → 唯一写串口出口」做成了封闭管线：

```
钩子线程 ── FrameBatch ─┐
                       ├─→ SyncSender<AppEvent> ─→ Runtime::handle ─→ Host::write_frame ─→ COM3
脚本 Runner ─ FrameBatch ┘        （AppEvent::Frames，只有 Capturing 才写出）
```

把脚本实现成「按时间轴产出 `FrameBatch` 的纯逻辑调度器」，复用 `AppEvent::Frames`，就能不改 `Runtime` 主体、不改固件、不改 golden 协议表。

| 维度 | 判定 | 说明 |
| --- | --- | --- |
| 技术可行性 | **可行** | 复用既有帧管线 + 单一消息循环；零固件/协议改动 |
| 改动面 | 中小 | 新增 1 个纯逻辑 crate；改 `pc-remote` / `hooks` / `hotkey` / `tray` / `config` 的接线层 |
| 对既有 362 用例的影响 | 可控 | 不动 `state-machine` 四态、不动 `Effects` 容量 4、不动协议三处单一事实来源 |
| 主要硬约束 | 时序 / 互斥 | 按键必须自己保温 ≥100ms；脚本帧与物理帧必须互斥；主循环禁止 sleep |
| 主要不可行项 | 3 类 | 绝对坐标点击、中文/Unicode 文本输入、媒体键（CONSUMER） |
| 主要风险 | 中 | 6KRO 双 `Translator` 实例一致性、固件日志洪流、卡键/紧急停止 |

**不建议**的三件事：① 引入 Lua/Rhai/JS 等嵌入式脚本语言（执行任意代码、增大单文件体积、破坏"纯逻辑可测"红线）；② 把脚本存进固件 flash 由 C3 执行（ROM 维护模式评估已证：C3 无 U 盘能力，分发门槛高，且 4 MB flash 分区需重排）；③ 把脚本塞进 `state-machine` 变成第五个状态（会连锁改动 Effects / 托盘文案 / 全部状态迁移用例）。

---

## 1. 能力边界：能做什么、不能做什么

| 能力 | 判定 | 依据 |
| --- | --- | --- |
| 顺序按键 / 组合键（Ctrl+C 等）/ 长按 / 松开 | ✅ | 协议 `KEY_DOWN/UP`（mod 为该帧掩码），`serial-protocol::key_down/mod_down` 等已封装 |
| 打字（**ASCII 键盘可表达的键**） | ✅ | 逐 HID Usage ID 发送；`hid-translator::keys.rs` 有完整 VK→HID 映射可复用为键名表 |
| 相对鼠标移动 / 点击 / 拖拽 / 滚轮 / 横向滚轮 | ✅ | `MOUSE_MOVE`(buttons+int16×2)、`MOUSE_BTN`、`WHEEL`、`WHEEL_H`(AC Pan) 均已实装 |
| 延时、有限次数重复、停止/中止 | ✅ | 纯调度逻辑，PC 侧实现 |
| 热键触发 / 托盘菜单触发 | ✅ | `RegisterHotKey` 线程已存在；`tray-icon` 已有 `Submenu` 范式（速度子菜单） |
| 录制 → 回放 | ✅（P2） | 录制钩子已产出的 `FrameBatch` + 时间戳，天然含 100ms 保温 |
| 中文 / Unicode 文本、粘贴、剪贴板 | ❌ | HID 只传 Usage ID，没有文本/剪贴板通道；手机输入法由手机侧决定 |
| **绝对坐标点击**、「点击某图标」 | ❌ | 鼠标报告是 `int8` **相对量**（`ble_hid.c:272 clamp_to_i8`），无绝对坐标、无指针位置回读、无归零命令；Android 指针起点未知 |
| 多指手势 / 缩放 | ❌ | Report Map 无 Touch/多指 Collection |
| 媒体键、Home/Back、音量 | ❌（现状，已决定暂不做） | `CMD_CONSUMER` 固件回 `NACK 0x04`（`cdc_rx.c:230`）；启用需改 Report Map + `MAX_RPTS 3→4` + **手机忘记设备重配对**，完整解释见 §10 |
| Win 键 | ⚠️ 默认关 | `forward_gui=false`；可配置打开，但仅在现有 VK→HID 映射内 |
| X1/X2 鼠标侧键 | ❌ | 鼠标 Report Map buttons 只有 3 位 |
| 条件分支 / 读屏 / 变量 / 图像识别 | ❌（不建议） | 无手机端反馈通道，属另一个产品形态 |
| PC 本机自动化（SendInput） | ❌（不属本链路） | LL 钩子明确忽略 `LLKHF_INJECTED` / `LLMHF_INJECTED`（`hook.rs:15`），注入输入不会进转发链路 |

> 一句话：这是**单向盲注入**。脚本能可靠表达「一串键与相对位移」，不能表达「当前屏幕上发生了什么」。

---

## 2. 现状锚点（改动前必读的代码位置）

| 文件 | 符号 | 与脚本的关系 |
| --- | --- | --- |
| `pc-app/pc-remote/src/main.rs` | `'run` 主循环（622–764）、`POLL_MS=2`（58）、`thread::sleep`（763） | 脚本 tick 的唯一挂载点；**禁止在此 sleep** |
| `pc-app/pc-remote/src/runtime.rs` | `AppEvent`（27–45，`#[derive(Copy)]`）、`Frames` 分支（237–245）、`Host::write_frame`（73） | 帧的唯一门控与唯一写出口 |
| `pc-app/hid-translator/src/lib.rs` | `FrameBatch`（115–148，`MAX_FRAMES_PER_EVENT=8`）、`InputEvent`（99）、`Translator::translate`（251） | 帧批次的容量上限；键名表来源 |
| `pc-app/pc-remote/src/hooks.rs` | `HookBridge::emit_frames`（91–97）、`HotkeyHandle::spawn`（116） | 物理帧互斥点；新热键的接线点 |
| `pc-app/input-hook/src/hook.rs` | `SharedState.translator`（85）、`is_capturing()`（163/241） | **钩子线程另有一份 Translator**，与 Runtime 的实例互不知情 |
| `pc-app/input-hook/src/classify.rs` | `decide_keyboard_action`（69–80） | `capturing=false` 时 Q 组合在钩子层失效，只剩全局热键 |
| `pc-app/hotkey/src/lib.rs` | `HOTKEY_ID_CAPTURE/RELEASE`、`HotkeySet::register`（57） | 目前只注册 K/Q 两个 ID，`id_to_event` 只映射 Capture/Release |
| `pc-app/tray/src/win.rs` | `Submenu::new/append`（84–98）、`poll_actions`（160） | 动态脚本子菜单的现成范式；菜单对象必须长命 |
| `pc-app/tray/src/lib.rs` | `TrayAction`（133–150，`Copy`）、`menu_id_to_action`（180） | 新增 `RunScript(u8)` / `StopScript` 变体，仍是 Copy |
| `pc-app/pc-remote/src/config.rs` | `[hotkeys] v1 不开放` WARN（361–363）、模板（399） | 仅约束 K/Q，按 §9.1 决策**保持不动**；脚本热键改为脚本文件自带 |
| `firmware/.../ble_hid.c` | `hid_combo_report_map[]`（46–91，**121 B**）、3 个报告 | 设备「能力说明书」；`sdkconfig:1147 MAX_RPTS=3` 已占满 → 媒体键需固件改造，见 §10 |
| `firmware/.../cdc_rx.c` | `cdc_frame_dispatch`（185，每帧 `ESP_LOGI`）、命令集（135–151） | 脚本帧全部走既有 CMD，无需新命令 |
| `firmware/.../ble_hid.c` | `HID_KEY_HOLD_MS=100`（205）、`hid_send_key`（417）、`hid_key_down/up`（371/386） | **保温只存在于 ASCII 通道**；二进制路径不保温 |

---

## 3. 八条硬约束（决定了实现方式，不是可选项）

### 3.1 按键必须自己保温 ≥100 ms

`HID_KEY_HOLD_MS=100` 的 `vTaskDelay` 只在 `hid_send_key()`（ASCII 调试通道）里；二进制 `KEY_DOWN`/`KEY_UP` 路径（`hid_key_down` / `hid_key_up`）**不延时**，按下多久完全由 PC 端帧时序决定。手机 BLE 连接间隔通常 30–45 ms，若 `down` 与 `up` 在同一轮询窗口内到达，手机只采样到「全 0」→ **吞键**。

→ `tap` 步骤必须编译为 `KEY_DOWN → ≥100 ms → KEY_UP`；鼠标点击同理（`hid_mouse_btn_down/up` 也无保温）。这是脚本引擎最容易写错、真机最难查的一条。

### 3.2 只有 `Capturing` 才转发帧

`runtime.rs:237–245`：非捕获态 `AppEvent::Frames` **整批静默丢弃**。脚本执行前必须已处于 `Capturing`（K / 菜单接管 / 双击），否则日志一切正常但手机没反应。建议在 `ScriptManager::start` 里显式检查 `rt.is_capturing()`，不满足则 WARN 并拒绝启动。

### 3.3 主循环 2 ms、时间必须外部注入

`main.rs:58/763` 每轮 `sleep(2ms)` 是唯一节拍源，托盘泵 / 串口读 / 心跳都靠它。脚本**绝不能** `thread::sleep` 或起一个「按脚本时间轴 sleep」的线程去阻塞主线程。正解是纯逻辑 `Runner::tick(now_ms) -> FrameBatch`，与 `Heartbeat`（`serial-com/src/heartbeat.rs` 红线：`now` 全部外部注入）同构，天然可单测。

### 3.4 `AppEvent` 是 `Copy`、`FrameBatch` 只有 8 帧

`runtime.rs:27` 的 `#[derive(Clone, Copy)]` 意味着新增的脚本事件只能携带 `u8` 索引 / 小型枚举，**不能带脚本名 `String` 或路径**；脚本内容由主线程的 `ScriptManager` 按 ID 持有。每轮 tick 最多产 8 帧，超出必须留到下一轮（大位移拆帧已有 `max_split_segments=8` 的同类处理）。

### 3.5 两份 `Translator` 互不知情

钩子线程（`hook.rs:85`）与 `Runtime`（`runtime.rs:140`）各持一份 `Translator`，各自跟踪 6KRO 槽与滚轮累积。若脚本帧经任一 `Translator` 翻译，另一份的槽位视图就是错的，叠加物理按键极易触发 `NACK 0x05 KBD_FULL`，而 `runtime.rs:217–225` 收到该 NACK 会 `reset()` + 强发 `RELEASE_ALL`，把正在跑的脚本拦腰打断。

→ **脚本帧绕过 Translator**，由 `script-engine` 直接用 `serial-protocol` 的 typed 构造函数产 `Encoded`；每个按键动作强制成对 down/up；脚本结束 / 中止 / 出错 / 断连 / 退出一律追加 `RELEASE_ALL` 兜底固件位图。Runner 还要订阅 `Link(Nack)` 并中止当前脚本。

### 3.6 物理帧与脚本帧必须互斥，但不要动 `capturing` 原子位

最省事的写法是「脚本运行时把 `capturing` 置 false」，但 `classify::decide_keyboard_action`（69–80）在 `capturing=false` 时不认 Q 释放组合 → **Ctrl+Alt+Shift+Q 在钩子层失效**，紧急停止只剩全局热键，风险不可接受。

→ 新增独立 `script_running: Arc<AtomicBool>`；`HookBridge::emit_frames`（`hooks.rs:91`）开头检查并直接丢弃物理帧，`capturing` 原子位保持不变（K/Q 识别、状态机、托盘全部不受影响）。PC 本机输入在 `suppress=true` 时仍被屏蔽，与捕获态语义一致。

### 3.7 单串口长持 + 固件日志洪流

COM3 由 `pc-remote` 一个进程长持（开→发→关会复位 C3 并断 BLE）；`firmware/send_frame.py` 等脚本**不得并行**。固件每收一帧打一条 `ESP_LOGI("RX frame ...")`（`cdc_rx.c:187`），每次报告再打一条（`ble_hid.c:340`），全部写进同一 COM3 stdout。脚本高频发帧时上行日志量远大于帧本身，会挤占 PC 侧读缓冲并拖慢固件接收。

→ 帧率上限（建议 ≤50 帧/s，实际 100 ms 保温已把键盘限制在 ~10 键/s）；鼠标移动按 `MAX_MOVE=1016` 与 int8 报告上限拆帧并限速；不在脚本里做毫秒级连续位移流。若要进一步降噪，才考虑固件侧把 dispatch 日志降为 `ESP_LOGD`（**这会破坏零固件改动**，列为可选优化）。

### 3.8 自定义热键必须走「脚本自带声明」，不动 `[hotkeys]` 契约

`config.rs:361` 对 `config.toml` 里出现 `[hotkeys]` 一律 WARN 并忽略，因为 **K/Q 硬编码在钩子/热键/tooltip 三处**，且钩子层依赖 Q 做紧急释放。按 §9.1 的决策，这条契约**保持 v1 不开放**（K/Q 仍不可改），自定义热键改为写在每个脚本文件里（`hotkey = "Ctrl+Alt+F1"`），由 `hotkey::parse_hotkey` 纯函数解析，与 `config.rs` 解耦。

`RegisterHotKey` 是线程级、全局唯一：脚本热键必须与 K/Q 在**同一个热键线程**注册，且冲突/被占用时**逐个 WARN 并跳过**（降级为仅菜单启动），不能像 K/Q 那样只当双保险静默吞掉。现有 `HotkeySet::register()` 是 `?` 链式失败即整体退出，必须改成「部分成功 + 返回失败清单」；`hooks.rs:139–147` 的自定义消息泵加 `id_to_script` 分支。

---

## 4. 推荐架构

| 层 | 组件 | 职责 | 依赖红线 |
| --- | --- | --- | --- |
| 纯逻辑 | **新 crate `script-engine`** | TOML 解析 → `Vec<Step>` 校验；`Runner::start/tick(now_ms)/abort()`；产 `FrameBatch`；保温/拆帧/限速 | 只依赖 `serial-protocol` + `hid-translator`（键名表），零 Windows、零 IO、可 `cargo test` |
| 编排 | `pc-remote/src/script_manager.rs`（新） | 扫目录、ID↔脚本映射、运行状态、`now_ms` 注入、清键兜底、日志统计 | 只在主线程持有，**不进 `Runtime`** |
| 触发 | `hooks.rs` / `hotkey/src/lib.rs` | `parse_hotkey` 纯解析 + 脚本热键 ID（可自定义，脚本自带）+ 停止热键；`script_running` 原子位 | 仍不依赖 `serial-com`；注册冲突逐个降级 |
| 触发 | `tray/src/{lib,win}.rs` | 「脚本」子菜单（列出可用脚本）+ 停止项；`TrayAction::RunScript(u8)` / `StopScript` | 菜单对象长命；id→action 纯函数可测 |
| 配置 | `config.rs` | 可选 `[scripts]` 目录/限速；**`[hotkeys]` 契约保持不动** | 坏脚本 = WARN 跳过，绝不中断启动（沿用 8.3 约定） |
| **固件 / 协议 / 状态机** | — | **不改** | 保住 golden 表、Effects 容量 4、362 用例 |

数据流：

```
[托盘菜单 / 全局热键]  ──RunScript(id)──→ 主线程 ScriptManager
                                            │ ① 校验 rt.is_capturing()
                                            │ ② script_running = true（HookBridge 丢弃物理帧）
                                            │ ③ 每轮主循环 runner.tick(now_ms) → FrameBatch
                                            ▼
                                   AppEvent::Frames(batch)
                                            ▼
                     Runtime::handle → Capturing 门控 → Host::write_frame
                                            ▼
                        COM3 → C3 帧分派 → BLE HID 报告 → 手机
  结束/中止/Q/断连/退出 ─────────────────→ RELEASE_ALL + script_running=false
```

**为什么不加 `AppEvent::ScriptFrames`**：复用 `Frames` 即可零改 `Runtime`；若需要区分日志与统计（例如 `[STAT] script_frames`），再加一个 `AppEvent::ScriptFrames(FrameBatch)` 分支并补 2 条单测，二者都安全。

### 脚本格式（声明式 TOML，示例）

```toml
name = "解锁并打开相机"
hotkey = "Ctrl+Alt+F1"   # 可选、可自定义；不写或注册失败 = 仅托盘菜单启动
# 键名只允许白名单：a-z / 0-9 / F1-F12 / ENTER / TAB / ESC / CTRL / SHIFT / ALT / 方向键 ...
[[steps]]
op = "tap"        # 自动展开成 down → 100ms → up
key = "SPACE"

[[steps]]
op = "sleep"
ms = 300

[[steps]]
op = "combo"      # 修饰键按帧掩码规则成对发送，普通键帧 mod=0
keys = ["CTRL", "C"]

[[steps]]
op = "move"       # 相对位移；由引擎按 int8 上限拆成多帧
dx = 120
dy = -40

[[steps]]
op = "click"
button = "left"   # down → ≥100ms → up

[[steps]]
op = "wheel"
delta = -3

[[steps]]
op = "repeat"
times = 3
```

解析期校验（全部纯函数、可单测）：未知 op / 未知键名 / 非法或重复的热键字符串 / 步数上限 / 单步延时范围 / 总时长上限 / 循环次数上限 / 文件大小上限 / UTF-8 / 目录中不允许子目录穿越。**不执行任何用户代码**，这是与「嵌入 Lua」相比最大的安全与可测性收益。

脚本目录建议 `%APPDATA%\PC-BT-Remote\scripts\`，与 `config.toml` / `pc-remote.log` 同目录（8.11 已建立该目录约定）。

---

## 5. 改动清单（文件级）

| 文件 | 动作 | 内容 |
| --- | --- | --- |
| `pc-app/Cargo.toml` | 改 | `members` 加 `script-engine`，`workspace.dependencies` 加一项 |
| `pc-app/script-engine/` | **新增** | `Cargo.toml` / `src/lib.rs`（解析、校验、Runner、键名表）+ 单测 |
| `pc-app/pc-remote/src/script_manager.rs` | **新增** | 目录扫描、ID 映射、运行/停止、清键兜底 |
| `pc-app/pc-remote/src/main.rs` | 改 | 初始化 Manager、主循环每轮 `tick`、托盘/热键事件分派、`--help` 文案、退出清理 |
| `pc-app/pc-remote/src/runtime.rs` | 可选改 | 仅当需要 `ScriptFrames` 分支时；否则不动 |
| `pc-app/pc-remote/src/hooks.rs` | 改 | `script_running` 原子位 + 消息泵加 `id_to_script` 分支 + 紧急停止；注册冲突 WARN 降级 |
| `pc-app/hotkey/src/lib.rs` | 改 | `parse_hotkey` 纯解析、脚本 ID 常量、`HotkeySet::register_with`（部分成功 + 失败清单）、`id_to_script` 纯映射 |
| `pc-app/tray/src/lib.rs` + `win.rs` | 改 | 脚本 `Submenu`、`RunScript(u8)` / `StopScript`、`menu_id_to_action` 前缀解析 |
| `pc-app/pc-remote/src/config.rs` | 可选改 | 仅按需加 `[scripts]` 目录/限速；**`[hotkeys]` WARN、模板注释、8.3 单测均不动** |
| `firmware/**`、`serial-protocol/**`、`state-machine/**` | **不改** | 红线：协议三处单一事实来源、Effects 容量 4、固件 golden |
| `docs/phase9.md`、`--help`、README | 新增/改 | 实施后补；本文作为评估稿保留 |

---

## 6. 验收矩阵（沿用「先完整性 → 再端到端」）

### 6.1 无硬件（纯逻辑，可自动化）

| # | 判据 |
| --- | --- |
| 1 | `tap` 展开为 `KEY_DOWN → ≥100ms → KEY_UP`，帧字节与 `dump_frames` golden 一致 |
| 2 | 组合键帧的 mod 只出现在修饰键自身帧（普通键帧恒 `mod=0`），不踩 `&=~` 坑 |
| 3 | 单个 tick 产帧 ≤8；超长位移被拆到后续 tick，不乱序、不丢帧 |
| 4 | `tick(now)` 时间外部注入：同一 `now` 重复调用不推进，跨 deadline 才推进 |
| 5 | `abort()` / 脚本末尾 / 收到 `NACK 0x05` 都产 `RELEASE_ALL` |
| 6 | 坏脚本（未知 op/键名、超时长、超大文件、非 UTF-8）→ WARN 跳过且不 panic |
| 7 | 菜单 id ↔ 脚本索引映射、未知 id 返回 `None`；`TrayAction` 仍是 `Copy` |
| 8 | 热键 ID ↔ 脚本索引纯映射；注册失败降级路径有 WARN |
| 9 | 非 `Capturing` 时 `start` 被拒绝；脚本帧在非捕获态不写出 |
| 10 | workspace 全量回归 ≥362 passed，clippy / release 静态 CRT 构建不退化 |
| 11 | `parse_hotkey` 白名单：`"Ctrl+Alt+F1"` 命中、`"Ctrl+Alt+Win"`（无主键）/ 未知键 / 大小写 / 多余空格 / 重复修饰键均按约定拒绝或归一；纯函数无需 Windows |
| 12 | 重复热键、热键被占用（模拟 `register_with` 返回失败清单）→ 只有该脚本降级为「仅菜单」，K/Q 与其余脚本热键仍注册成功；`config.rs` 的 `[hotkeys]` WARN 单测不退化 |

### 6.2 真机（必须物理按键 + 目视手机）

| # | 判据 |
| --- | --- |
| 1 | 单个 `tap` 在手机输入框可见字符；`sleep 300` 后第二个字符可见 |
| 2 | 脚本运行时敲物理键：手机**无**额外输出（互斥生效）；`Ctrl+Alt+Shift+Q` 仍能停止并释放 |
| 3 | 脚本中途按 Q / 拔线 / 托盘退出：手机无卡键、无残留按下（RELEASE_ALL 生效） |
| 4 | 相对移动 / 点击 / 滚轮按脚本顺序可见；方向不反向弹回 |
| 5 | 默认日志级别下无 NACK 洪流；`[STAT]` 丢失/丢弃计数不增长 |
| 6 | 30 分钟长稳：零 panic / error / HeartbeatTimeout / Disconnected |
| 7 | 关闭 `idf.py monitor`；**不得**与 `firmware/send_frame.py` 等「开→发→关」脚本并行 |

> 注：物理按键验收只针对「互斥 / 停止」等钩子路径；脚本帧本身不经 LL 钩子，不受 `INJECTED` 忽略规则影响，因此脚本动作可以自动化回放——这是该功能的附带收益。

---

## 7. 分期建议

| 期 | 范围 | 出舱条件 |
| --- | --- | --- |
| **P0 最小可用**（已按 §9 定稿） | 手机端回放；单脚本、**脚本文件自带可自定义热键** + 托盘菜单；声明式序列（tap/combo/sleep/move/click/wheel）；Q / 停止热键、RELEASE_ALL 兜底、注册冲突降级 | 6.1 全绿 + 6.2 #1–#3 通过 |
| **P1 可用** | 多脚本目录与子菜单、可配脚本目录/限速、日志统计、录制回放 | 6.1/6.2 全绿 + 30 min 长稳 |
| **P2 可选，已决定暂不做** | CONSUMER 固件扩展（媒体键/Home）：改 Report Map（121 B → 更长）+ `MAX_RPTS=4` + **每台手机忘记设备重配对**；固件日志降级。完整代价见 §10 | 独立立项决策，与脚本功能解耦 |

---

## 8. 风险登记

| 风险 | 影响 | 缓解 |
| --- | --- | --- |
| 保温不足导致手机吞键 | 脚本「看起来跑了」但手机没反应，最难排查 | 引擎层强制 `tap ≥100ms`；单测锁死；真机 #1 验收 |
| 双 `Translator` 槽位不一致 → `KBD_FULL` NACK | 脚本被打断、清键帧乱入 | 脚本绕过 Translator；运行期屏蔽物理帧；订阅 NACK 中止 |
| 中止路径遗漏 → 手机卡键 | 手机端键一直按住 | 统一收敛到 `ScriptManager::stop()`，挂载 Q / 断连 / 退出 / 错误 / shutdown_plan |
| 改 `capturing` 原子位做互斥 | Q 在钩子层失效，紧急停止降级 | 用独立 `script_running` 位；`classify.rs` 不动 |
| 固件日志洪流 / COM3 带宽 | 帧延迟、PONG 迟到、心跳误报 | 帧率上限；必要时固件日志降 `ESP_LOGD`（打破零固件改动，需另评估） |
| 热键被其它程序占用 | 用户以为功能坏了 | 注册失败 WARN + 菜单仍可用；`id_to_script` 单测 |
| 脚本文件被替换 / 恶意内容 | 单向盲注入被滥用于刷量、误触支付/锁屏 | 声明式 DSL 不执行代码；固定目录；步数/时长上限；文档明示禁止在锁屏、支付、验证码场景使用 |
| 绝对坐标点击的期待落差 | 用户误以为能「点图标」 | 文档与 UI 文案前置说明：只支持相对位移，推荐键盘导航（Tab / 方向键 / Enter） |

---

## 9. 决策记录（2026-11-11 拍板）

| # | 议题 | 决策 | 对方案的影响 |
| --- | --- | --- | --- |
| 1 | 目标端 | **手机端回放**（`PC → USB CDC → C3 → BLE HID`） | 评估全文有效；「脚本 = 第二条帧生产者、**固件零改动**」的核心结论成立。PC 本机自动化不在范围内 |
| 2 | 热键策略 | **可自定义** | 采用「脚本文件自带 `hotkey` 声明」，而非开放 `config.toml` 的 `[hotkeys]` 段；详见 9.1 |
| 3 | 媒体键固件改造 | **暂不做**（P2 独立决策） | 见 §10 专题。脚本 P0/P1 完全不依赖它；绝对坐标点击仍**不可**通过固件改造解决 |

### 9.1 自定义热键的落地方式（含一个减面决定）

「热键可自定义」最直觉的做法是开放 `config.toml` 的 `[hotkeys]` 段。但 `config.rs:361` 那条契约针对的是 **K/Q 两个系统级热键**——它们硬编码在钩子、热键、tooltip 三处，且钩子层 `classify.rs` 依赖 Q 做紧急释放。开放段等于把「8.3 明确不开放」的约定、`hotkeys_and_unknown_sections_warn` 单测、K/Q 三处一致性一起推倒重来，收益却只是换个地方写热键字符串。

→ **更优解：让每个脚本文件自己声明热键**（`hotkey = "Ctrl+Alt+F1"`）：

- `config.toml` 的 `[hotkeys]` 段**保持 v1 不开放**，K/Q 仍不可改 → `config.rs` 基本零改动，8.3 契约与现有单测不退化。
- 新增纯函数 `hotkey::parse_hotkey(&str) -> Option<HotkeySpec>`：白名单解析修饰键（Ctrl/Alt/Shift/Win）+ 主键（A–Z / 0–9 / F1–F24 / 方向键 / 空格 / Tab 等），非法字符串 → WARN 并跳过该热键（脚本仍可从菜单启动）。
- `HotkeySet::register_with(extra)` 在**热键线程内**一次性注册 K/Q + 每个脚本一个 ID（建议 `100 + 脚本索引`）。Windows `RegisterHotKey` 是线程级、全局唯一，冲突/被占用时须**逐个 WARN 并跳过**；现有 `register()` 是 `?` 链式，必须改成「部分成功 + 返回失败清单」，否则一个脚本热键被占用会把 K/Q 一起带崩。
- `hooks.rs` 自定义消息泵在 `id_to_event` 返回 `None` 时再查 `id_to_script(id) -> Option<u8>` → 发 `AppEvent::RunScript(u8)`。`AppEvent` 是 `Copy`，`u8` 索引符合 §3.4；脚本内容仍由主线程 `ScriptManager` 按 ID 持有。
- **停止**：`Ctrl+Alt+Shift+Q` 作为兜底（释放捕获态时脚本一并停止，见 §3.6 不动 `capturing` 原子位），另可加固定 `StopScript` 热键；托盘「脚本」子菜单始终可用，是热键注册失败时的降级路径。
- 无 `hotkey` 字段 = 仅菜单启动；多个脚本声明同一组合 → 后加载者 WARN 并降级为仅菜单。

因这条决策，原分期表中「修订 `[hotkeys]` 契约」一项**取消**，改为「脚本自带热键解析 + 注册冲突降级」，且 **P0 就包含自定义热键**。

---

## 10. 专题：什么叫「媒体键做固件改造 + 重配对」

> 这一节回答「不理解」的那一点。它和脚本功能**没有依赖关系**，读不懂可以先跳过，不影响 P0/P1 实施。

### 10.1 「媒体键」是什么

指**不属于键盘、也不属于鼠标**的那类手机操作：音量 +/−、静音、播放/暂停、上一曲/下一曲、Home、返回、亮度、拍照、唤醒语音助手等。在 USB HID 规范里它们归 **Consumer Control（Usage Page `0x0C`）**，与键盘（`0x07` Key Codes）、鼠标（Generic Desktop / Button）是三套独立的「用法编号」。所以它们不是「键盘上某个特殊键」，发一个 `KEY_DOWN` 带某个 keycode 是变不出来的。

### 10.2 现在为什么发不出去（三层现状）

| 层 | 现状 | 代码位置 |
| --- | --- | --- |
| PC 侧协议 | `0x06 CONSUMER` 这条命令**已经定义且能编码**，payload 是 `usage(uint16)` | `serial-protocol/src/lib.rs:76 / 406` |
| 固件分派 | 命令被列为合法，但收到后只打 WARN 并回 **`NACK 0x04 UNSUPPORTED_CMD`**，不产生任何 BLE 报告 | `cdc_rx.c:230–235`、`cdc_rx.h:40` |
| 蓝牙能力清单 | 固件向手机声明的 **HID Report Map（当前 121 字节）** 里只有三段：键盘输入报告（ID=1）、键盘 LED 输出报告、鼠标输入报告（ID=2）；**没有 Consumer 这一段** | `ble_hid.c:46–91` |

打个比方：设备连上手机时要交一份「说明书」，写明「我会发哪几种报告、每种报告几个字节、每个字节什么意思」。手机只认说明书里登记过的报告。现在说明书里没有「音量+」这一项，就算 PC 把 `0x06` 帧送到固件，固件也没有可填的报告格式——所以阶段 3 干脆让它回 NACK，这是**有意的预留**，不是 bug。

另外还有一个容量上限：`sdkconfig:1147` 的 `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=3` 是 NimBLE HID Service 能容纳的报告数，当前 3 个槽位已被「键盘输入 / LED 输出 / 鼠标输入」占满，新增 Consumer 输入报告（ID=3）必须把上限提到 ≥4。

### 10.3 「固件改造」具体要动什么

1. 在 `ble_hid.c` 的 `hid_combo_report_map[]` 里追加 Consumer Control Collection（`0x05,0x0C` Usage Page + `0x85,0x03` Report ID + 若干 16 bit usage），说明书从 121 字节变长，报告数 3→4。
2. `sdkconfig.defaults` 加 `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=4`；按本项目既定经验，**必须删掉 `sdkconfig` 重新 build 一次**才会生效（`set-target` 不合并 defaults）。
3. `cdc_rx.c` 的 `CMD_CONSUMER` 分支实现 `usage → Consumer 报告` 的转换，并同样遵守「按下 ≥100 ms 再松开」（§3.1），否则手机吞键；`hid_key_release_all()` 也要清 Consumer 状态。
4. 编译 + `flash.bat`（`--no-stub`）重烧 bootloader / 分区表 / app。

也就是说：要**改 C 代码、改编译配置、重新编译、重新烧录**，还要重跑一遍 HID 真机验收（历史上 2.6 手机端验收就卡在组合 Report Map 相关项）。这会打破本次评估最大的优势——「固件 / 协议 / 状态机零改动，362 条用例不动」。

### 10.4 「重配对」是什么，为什么躲不掉

**是什么**：不是断开再连一次，而是在手机蓝牙设置里对 `PC-BT-Remote` 执行「**忘记此设备 / 取消配对**」，删除配对关系，再重新搜索并配对一次。必要时还要在设备侧用串口 `\c` 清掉 bonding 记录再重启。**每一台已配过对的手机都要做一次**。

**为什么**：手机在首次配对时把这份「说明书」（HID Report Map）连同 GATT 服务结构、加密密钥一起**缓存**了；设备侧 bonding 密钥也存在 C3 的 NVS 里。改了固件说明书，但蓝牙地址没变、配对关系还在，手机仍按**缓存的旧说明书**去解析收到的报告——新增的 Consumer 报告要么被丢弃，要么按旧长度错位解析，甚至键鼠一起变得不正常。只有删除配对、重新走一遍完整的配对 + 服务发现流程，手机才会重新读取新的说明书。

> 这也解释了历史经验里那句「重烧固件后手机须取消配对→重新配对，只点连接不够」（`docs/phase3.md:498`、`phase3.md:590`、`phase8` 真机记录）。它和「只读 flash 做维护不丢配对」不矛盾：后者是**不改动、不重写**，前者是**设备能力声明变了**。

### 10.5 代价 / 收益与建议

| 项 | 内容 |
| --- | --- |
| 收益 | 脚本里能写「音量+」「播放/暂停」「Home」等一键动作；Android 上个别场景比键盘导航更直接 |
| 代价 | 打破零固件改动；一次完整 build + 烧录；所有已配对手机忘记重配；重跑 Report Map 自检 / NACK golden / 手机端键鼠回归；`enable_consumer` 配置项需从「强制回退 false + WARN」改为可用 |
| 对脚本主功能 | **无影响**。脚本需要的按键（含组合键、长按）、相对鼠标、点击、滚轮、延时、循环全部走现有 `01–05 / 07 / 08` 命令，P0/P1 不需要 Consumer |
| 建议 | **保持 P2 独立决策，现在不做**。先交付脚本功能；等确认真需要媒体键、且愿意承担重配对成本时，单独立项做固件扩展并同步更新协议三处单一事实来源与 `phase3` 附 2 |

### 10.6 三个常见误解

- ❌「刷了固件重启一下就生效」→ 手机侧缓存不因设备重启而刷新，必须忘记设备重配对。
- ❌「媒体键是脚本功能的一部分」→ 它是**固件能力**，脚本只是帧生产者；没有它脚本照样完整可用。
- ❌「改造固件就能实现绝对坐标点击」→ 两回事。绝对定位不可行是因为鼠标报告是相对量、设备无法回读手机指针位置（§1），改 Report Map 也补不出「当前坐标」这条反馈通道。
- ⚠️ 部分 Android 场景可用等价键盘键凑合（`ESC` 常对应返回、`Tab`/方向键/`Enter` 做导航、空格在部分播放器里是播放/暂停），但**不保证、不能写进验收判据**；真要可靠支持，只能走 10.3 的固件改造。
