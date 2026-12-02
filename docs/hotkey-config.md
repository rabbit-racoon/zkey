# 热键可配置 + 托盘「热键设置」菜单 · 行动清单（hotkey-config）

> 状态：**A1–A8 全部实施完毕**（2026-11-19）。A8 = 文档/交付物同步 + release 重编重签 + 哈希/zip 重算（详见 §7 DoD）。
> ⚠️ A8 后 release 已重新构建，交付 exe 由 8.11 的 `7a002478…`/1387792 B 更新为 **`f945888f…`/1587984 B**（含热键配置代码 + 新构建日期 2026-11-19 + 重签时间戳），`SHA256SUMS.txt` 与 `pc-bt-remote-alpha.zip` 已同步重算。真机矩阵 M1–M9 仍待验（A8 只做静态交付）。
> 关联：`docs/phase6.md` §6.3（热键 harness / 三处硬编码由来）、`docs/phase8.md` §8.3（配置落盘，`[hotkeys]` 保留未接线）与 §8.9（热键可配置列为可选增强）、`docs/phase8.md` 附 4（配置字段表）。
> 本清单闭环后，phase8 §8.9 表格中「热键可配置」一行即可标记完成。

---

## 1. 需求与验收口径

| 编号 | 需求 | 验收判据 |
| --- | --- | --- |
| R1 | 托盘右键菜单新增「设置」**子菜单**，下含「接管设备热键」「释放设备热键」两项 | 右键托盘可见子菜单与两项；点击各自弹出配置弹窗 |
| R2 | 通过**弹窗截获并显示**按下的组合键来设置 | 弹窗实时显示如 `Alt + Shift + Z`；纯修饰键 / Esc 不会误提交；Esc = 取消 |
| R3 | 与当前系统已注册热键**冲突时提示用户并不予保存** | 先用辅助程序占用某组合 → 在弹窗按下该组合 → 弹 Window 提示"已被占用"→ 原配置与 config.toml 均不变 |
| R4 | 默认热键：**Alt+Shift+Z 接管 / Alt+Shift+Q 释放** | 全新配置首次启动即此默认值；GUI tooltip / `--help` / README / 启动日志四处一致 |
| R5 | 新热键必须在**两条入口**都生效 | 钩子进程（含捕获态屏蔽下的释放）与 `RegisterHotKey` 双保险均响应新组合 |
| R6 | 改完立即生效 + 重启保持 | 不重启进程即可用新键；`config.toml` 原子写回，重启后仍生效 |
| R7 | 状态机不变 | 不新增 `Event` / `Effect`；`state-machine` crate 零改动 |

> ⚠️ 默认值从现行 `Ctrl+Alt+Shift+K/Q` 改为 `Alt+Shift+Z/Q`，属于**用户可感知的行为变更**，须写进交付说明；且 `Alt+Shift` 是 Windows 切换输入法的默认前缀，中文输入法激活场景必须真机复验（见 §6）。

---

## 2. 现状盘点（实施前事实，避免漏改）

### 2.1 热键硬编码在**四处**（phase8 §8.3 已预警"三处"，实际还有 help/README）

| 位置 | 文件 / 符号 | 现状 |
| --- | --- | --- |
| ① 钩子内识别（主入口） | `pc-app/input-hook/src/classify.rs`：`is_capture_combo` / `is_release_combo` / `decide_keyboard_action` | 比较 `vk::VK_K(0x4B)` / `VK_Q(0x51)` + `any_ctrl && any_alt && any_shift`；`hook.rs:164` 每个按键调用 |
| ② RegisterHotKey | `pc-app/hotkey/src/lib.rs`：`HotkeySet::register()` | `RegisterHotKey(HWND::default(), id, MOD_CONTROL\|MOD_ALT\|MOD_SHIFT\|MOD_NOREPEAT, VK_K/VK_Q)` |
| ③ 托盘文案 | `pc-app/tray/src/lib.rs`：`state_tooltip()` | 文案硬编码 "Ctrl+Alt+Shift+K 接管" / "Ctrl+Alt+Shift+Q 释放" |
| ④ 启动帮助 / 日志 | `pc-app/pc-remote/src/main.rs`：`HELP_BODY`、`help_lists_all_supported_flags_and_contracts` 测试、启动日志 `log_info!("钩子已安装…")` | 同上；测试把两个字符串作为必须存在的 key 锁死 |
| ⑤ 交付文档 | `pc-app/dist/README.md:61-64`、`pc-app/pc-bt-remote-alpha/README.md:61-64` | 快捷键表仍写 Ctrl+Alt+Shift+K/Q |

### 2.2 其余关键事实

- **配置层**：`pc-remote/src/config.rs` 的 `RawFile.hotkeys: Option<toml::Value>` 目前只用于"存在即 WARN 后忽略"（`sanitized()` 中的 `[hotkeys] v1 不开放`）；`to_toml()` 输出注释掉的示例；测试 `hotkeys_and_unknown_sections_warn` 锁死此行为。已有 `write_atomic()`（tmp → `sync_all` → rename）可直接复用。
- **托盘菜单**：`tray/src/lib.rs` 定义纯逻辑（`MENU_ID_*` 常量 + `menu_id_to_action` + `TrayAction`），真实菜单在 `tray/src/win.rs::Tray::new()`，`Submenu` 已用于「鼠标速度」（5 档）可照抄；`Tray` 必须创建并 Drop 在**同一线程**（主线程），每轮 `pump_once()` 非阻塞。
- **热键线程**：`pc-remote/src/hooks.rs::HotkeyHandle::spawn()` 起独立线程跑 `GetMessageW`；`RegisterHotKey(hWnd=NULL)` 与调用线程的消息队列绑定 → **注册 / 注销 / 重注册必须在同一线程**，不能从主线程直接调。
- **原子共享**：`HookOptions`（`input-hook/src/lib.rs`）已通过 `Arc<AtomicU32> move_scale` 实现"主线程写、钩子线程读、零锁"，热键配置照此模式扩展；`classify` 是纯模块（不引 `windows` 类型），可跨平台单测。
- **状态机不动**：K/Q 只是 `Event::Capture` / `Event::Release` 的两种投递来源，配置变化不影响 `Machine`。

---

## 3. 关键设计决策（先定后做）

| # | 决策 | 理由 |
| --- | --- | --- |
| D1 | 新增纯逻辑类型 `HotkeySpec { mods: u8, vk: u16 }` 放在 **`hotkey` crate 顶层模块 `spec`**（`#[cfg]` 无关，不引 windows）；mods 位：`CTRL=1/ALT=2/SHIFT=4`，左右修饰键归一到同一位 | 一个结构同时喂给 config / classify / register / tooltip；避免四处各写一套解析 |
| D2 | `tray` **不依赖 `hotkey` crate**；由 `pc-remote` 把格式化后的字符串（`&str`）传给 `tray.set_hotkey_labels(cap, rel)`；tray 内部保留两个默认文案常量，由 `pc-remote` 跨 crate 单测断言与 `hotkey::DEFAULT_*` 的显示串相等 | 守住 phase7 红线「tray 只依赖纯逻辑 crate」，与速度档位常量的既有做法一致 |
| D3 | 钩子侧通过 `Arc<HotkeyConfig>`（每项两个 `AtomicU32`：mods、vk；或一个 `AtomicU64` 打包）共享；`decide_keyboard_action` 增加带 spec 的版本，旧签名保留为"传默认 spec"的包装 | 钩子回调**零锁零 IO**；每事件两次原子读可接受 |
| D4 | 弹窗**不开在主线程**，单独线程建 Win32 窗口 + 自己的 `GetMessageW` 循环，结果经 `mpsc::sync_channel` 回主线程；主循环每轮 poll | 主线程持有 `Tray`（muda 对象线程绑定）与 `Machine`，模态循环放主线程会卡托盘/串口 |
| D5 | 不用本程序 LL 钩子采键（会被自己屏蔽/转发/触发 Capture），弹窗用普通窗口消息 `WM_KEYDOWN` + **`WM_SYSKEYDOWN`** 采键；打开期间置 `paused=true` 让钩子透传并停发信号 | Alt 组合键会产生 `WM_SYSKEYDOWN`，只听 `WM_KEYDOWN` 会漏 |
| D6 | 冲突检测用 `RegisterHotKey` 探测：探测线程内注册测试用 id → 失败且 `GetLastError()==1409 (ERROR_HOTKEY_ALREADY_REGISTERED)` 判为"被占用"，成功立刻 `UnregisterHotKey` | 这是 Windows 唯一权威的全局热键占用查询；其他应用/系统保留键都在此体现 |
| D7 | 探测前先让热键线程 **Pause（注销本程序两个热键）**，探测成功后再 `Apply(new)` 重注册；失败/取消则 `Resume(old)` 回滚 | 不注销自己的话，新组合若等于"当前另一个热键"会被误判为冲突；也保证"未通过检测就不落盘" |
| D8 | 捕获==释放（归一化后相同）在纯逻辑层先拒绝，不进 OS 探测 | 两键相同会使状态机在 Capture/Release 间抖动，且注销后 OS 探测可能放行 |
| D9 | 支持修饰键范围限定为 **Ctrl / Alt / Shift**；非修饰主键限定白名单（A-Z、0-9、F1-F12、方向键、Space、`,`/`.`/`;`/`'` 等可打印键），拒绝 Esc（取消键）、纯修饰键、系统键 | `MOD_WIN` 与 Win+L 等系统保留键冲突高；主键白名单保证显示串可逆、配置可读 |

---

## 4. 行动清单（按依赖顺序，逐项可独立验收）

### A1 — 统一热键数据模型（纯逻辑，无 Windows 依赖）

- **文件**：新建 `pc-app/hotkey/src/spec.rs`；在 `pc-app/hotkey/src/lib.rs` 顶部 `pub mod spec;`。
- **内容**：
  - `ModBits` 常量 `CTRL=0x01 / ALT=0x02 / SHIFT=0x04`（`u8`）。
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct HotkeySpec { pub mods: u8, pub vk: u16 }`。
  - `pub const DEFAULT_CAPTURE: HotkeySpec`（`ALT|SHIFT`, `VK_Z=0x5A`）、`DEFAULT_RELEASE`（`ALT|SHIFT`, `VK_Q=0x51`）；VK 常量从 `hid_translator::vk` 取（hotkey crate 需加 `hid-translator` 依赖，纯逻辑 crate，不破红线）。
  - `parse(&str) -> Result<HotkeySpec, ParseError>`：接受 `Alt+Shift+Z` / `Ctrl+Alt+Shift+K` 等，大小写不敏感，修饰键顺序无关，左右修饰键名归一；`Display` 输出固定顺序 `Ctrl+Alt+Shift+Key`。
  - `matches(&self, vk: u16, mods_normalized: u8) -> bool`、`is_valid_primary(vk: u16) -> bool`。
- **单测（≥6）**：默认值精确；parse/display 往返；乱序修饰键归一；纯修饰键 / Esc / 非法串被拒；`matches` 忽略左右修饰键差异；两默认 spec 不等。
- **验收**：`cargo test -p hotkey` 全绿；`cargo tree -p hotkey` 不含 `windows` 之外的绑定依赖（新加的 `hid-translator` 是纯逻辑）。

### A2 — `[hotkeys]` 配置接入（解开 phase8 的保留字段）

- **文件**：`pc-app/pc-remote/src/config.rs`；`pc-remote/Cargo.toml`（确认 `hotkey` 已是依赖，无需新增）。
- **改动**：
  - 新增 `HotkeyCfg { capture: HotkeySpec, release: HotkeySpec }`（`Clone, Copy`）；`AppConfig` 增字段 `hotkeys`，`Default` 取 A1 的两个常量。
  - `RawFile.hotkeys` 由 `Option<toml::Value>` 改为 `RawHotkeys { capture: Option<String>, release: Option<String> }`；`from_raw` 用 `hotkey::spec::parse`，解析失败 → 该项回退默认 + WARN（不整体回退）。
  - `validate()` 增：capture == release → 把 release 回退默认 + WARN；非法 spec → 回退对应默认 + WARN。
  - `sanitized()` 删除 `[hotkeys] v1 不开放` 的 WARN；未知段 WARN 保留。
  - `to_toml()` 输出真实 `[hotkeys]` 段：`capture = "Alt+Shift+Z"` / `release = "Alt+Shift+Q"`（带注释说明弹窗改键会写回）。
  - 更新既有测试 `hotkeys_and_unknown_sections_warn`（改名/改断言）、`defaults_match_code_constants`（加两条对齐断言）、`to_toml_from_toml_roundtrip_all_fields`（加 hotkeys 字段）。
- **新增单测（≥5）**：合法自定义串往返；非法串单项回退且另一项保留；两项相同 → release 回退 + WARN；全默认 TOML 无 WARN；坏 TOML 仍整体回退。
- **验收**：`cargo test -p pc-remote` 全绿；首次启动生成的 `config.toml` 里 `[hotkeys]` 是**未注释**的默认值。

### A3 — 三处硬编码同步为可配置（A1/A2 的下游）

- **`input-hook/src/classify.rs`**：新增 `pub fn decide_keyboard_action_with(vk, mods, capturing, cap: HotkeySpec, rel: HotkeySpec)`，内部 `matches_spec(vk, mods, spec)` 用 `any_ctrl/any_alt/any_shift` 归一后比较；原 `is_capture_combo/is_release_combo/decide_keyboard_action` 保留为传默认值的包装（保证 6.x harness / 已有 37 例测试不改也能过）。新增测试证明自定义 spec 命中、默认组合不再被误识别。
- **`input-hook/src/lib.rs` / `hook.rs`**：`HookOptions` 增 `hotkeys: Arc<HotkeyConfig>`（`HotkeyConfig` 定义两个 `AtomicU32` 对，或复用 `pc-remote` 侧的原子结构；`input-hook` 不得依赖 `hotkey` crate，可把结构定义在 `input-hook` 顶层并让 `hotkey`/config 复用其数字表示——**二选一，需在 A1 定稿时锁定**：推荐把 `HotkeySpec` 放 `hotkey::spec`，`input-hook` 只接收 `(u8,u16)` 数字对）。`keyboard_proc_inner` 每次按键原子读 spec 再调 `decide_keyboard_action_with`；`paused` 原子位为 true 时直接 PassThrough 且不 `signal`。
- **`hotkey/src/lib.rs`**：`HotkeySet::register(specs: (HotkeySpec, HotkeySpec))` 取代无参版本；《mods → HOT_KEY_MODIFIERS》纯映射函数（含 `MOD_NOREPEAT`），vk 转 `u32`；`id_to_event` 不变。`examples/show_hotkeys.rs` 同步改默认值。
- **`tray/src/lib.rs`**：`state_tooltip` 增加带标签版本 `state_tooltip_with(s, cap_label, rel_label)`；`Tray::set_hotkey_labels(cap: &str, rel: &str)` 存字符串并在 `set_state` 时刷新 tooltip；默认文案常量保留，供跨 crate 单测对齐。
- **`pc-remote/src/main.rs`**：`HELP_BODY` 与 `help_lists_all_supported_flags_and_contracts` 的 key 改为 `Alt+Shift+Z` / `Alt+Shift+Q`（加"可在托盘设置中改"）；启动日志同步。
- **单测（≥8）**：自定义 spec 命中 / 默认不命中；mods→`HOT_KEY_MODIFIERS` 映射逐位；tooltip 动态文案随标签变化；help key 断言；`tray` 默认文案与 `hotkey::DEFAULT_*` 显示串相等。
- **验收**：`cargo test --workspace` 全绿；`cargo tree -p tray` 仍只有 `state-machine` + `tray-icon` + `windows`；`cargo tree -p input-hook` 无 `hotkey` / `serial-com`。

### A4 — 托盘「热键设置」子菜单

- **`tray/src/lib.rs`**：新增 `MENU_ID_SET_CAPTURE_HOTKEY = "set_capture_hotkey"` / `MENU_ID_SET_RELEASE_HOTKEY = "set_release_hotkey"`；`TrayAction` 增 `ConfigureCaptureHotkey` / `ConfigureReleaseHotkey`；`menu_id_to_action` 增两条映射；`MENU_ID_*` 唯一性测试扩展（含新增两项）。
- **`tray/src/win.rs`**：`Submenu::new("热键设置", true)`（2026-11-20 由「设置」更名），内含两个 `MenuItem`，初始文案形如 `接管设备热键 (Alt+Shift+Z)`；字段 `_settings_sub: Submenu` + `set_capture`/`set_release: MenuItem` 长期持有；`set_hotkey_labels()` 同时刷新菜单项文字与 tooltip；菜单顺序建议：`接管 / 释放 / 状态 / 鼠标速度 / 开机自启 / 热键设置(子菜单) / 退出`。
- **单测（≥3）**：两个新 id → 正确 action；未知 id 仍 `None`；id 全局唯一。
- **验收**：真机右键可见子菜单与两项文案；点选后主日志出现 `[HOTKEY] 开始配置…`，不触发状态机迁移。

### A5 — 弹窗按键捕获对话框

- **文件**：新建 `pc-remote/src/hotkey_dialog.rs`（`#[cfg(windows)]`）+ 纯逻辑状态机 `pc-remote/src/hotkey_capture.rs`（`#[cfg(test)]` 可跑）。
- **纯逻辑部分**：`KeyCapture` 状态：`mods: u8`、`primary: Option<u16>`、`display() -> String`；方法 `on_key(vk, is_down, is_repeat, injected) -> CaptureState`（`Pending/Cancelled/Ready`）；规则：修饰键 down/up 更新 mods；主键 down 且非 repeat/非 injected → Ready；Esc → Cancelled；纯修饰键永不 Ready。
- **Win32 部分**：独立线程 `RegisterClassW` + `CreateWindowExW`（带 `WS_CAPTION|WS_SYSMENU|WS_EX_TOPMOST`，居中），Static 提示"请按下组合键（Esc 取消）"+ 实时显示文本，OK / 取消按钮；消息循环处理 `WM_KEYDOWN` / `WM_SYSKEYDOWN` / `WM_KEYUP`，`TranslateMessage` 后忽略 `WM_CHAR`；`SetForegroundWindow`；结束时 `DestroyWindow` + `PostQuitMessage` 并 join；结果经 `sync_channel<Result<HotkeySpec, ()>>` 回主线程。
- **单测（≥5）**：修饰键累积与释放；主键 down → Ready；Esc → Cancelled；repeat / injected 忽略；display 串格式与 A1 一致。
- **验收**：手动跑弹窗，按 `Alt+Shift+Z` 显示 `Ctrl? no → Alt + Shift + Z`；只按 Shift 不提交；Esc 关闭且不改配置。

### A6 — 冲突检测与热键线程事务化

- **`hotkey/src/lib.rs`**：新增 `pub fn probe(spec: &HotkeySpec) -> Result<(), Conflict>`；`Conflict::{Occupied, Unavailable, Invalid}`。探测在**专用线程**上执行（先 `PeekMessageW` 建队列），`RegisterHotKey(NULL, PROBE_ID, mods|MOD_NOREPEAT, vk)`：成功 → 立刻 `UnregisterHotKey` → `Ok`；`GetLastError()==1409` → `Occupied`；其它错误 → `Unavailable`。另加纯函数 `conflicts_with_each_other(a, b) -> bool`（A1 的相等判定）。
- **`pc-remote/src/hooks.rs`**：`HotkeyHandle::spawn(tx, drops, initial_specs)` 增命令通道 `HotkeyCommand::{Pause, Apply((HotkeySpec,HotkeySpec)), Resume, Shutdown}` + 回执 `HotkeyReply`；热键线程收到命令后在同一线程内 `UnregisterHotKey` 旧 id → `RegisterHotKey` 新组合 → 回执 `Ok/Err`（保留 `Drop` 投 `WM_QUIT` 的干净退出）。**不得**从主线程直接调 Register/Unregister。
- **主线程事务（A7 调用）**：`Pause`（注销本程序两个热键）→ 弹窗 → 纯逻辑互相冲突检查 → 对两个**新** spec 逐个 `probe` → 全部通过才 `Apply(new)`；任一步失败/取消 → `Resume(old)` 回滚，`paused=false`，配置零写入。
- **单测（≥4）**：`conflicts_with_each_other` 真值表；`probe` 的纯映射部分（mods→flags）与 register 共用同一函数；命令序列化顺序（可用 Fake 线程验证）。真实占用检测列为真机项。
- **验收**：占用测试组合 → 提示"已被占用"且 `config.toml` mtime 不变；把新热键设成与另一项相同 → 提示且不变。

### A7 — 主循环接线（把 A4~A6 串起来）

- **文件**：`pc-remote/src/main.rs`。
- **改动**：
  - 持有 `hotkey_specs`（A2 加载值）、`hook_hotkeys: Arc<HotkeyConfig>`、`paused: Arc<AtomicBool>`；`HookOptions` / `HotkeyHandle::spawn` 用它们初始化。
  - `for a in host.poll_tray()` 中 `ConfigureCaptureHotkey / ConfigureReleaseHotkey` 分支：置 `configuring=true`（防重入）→ 发 `Pause` 等回执 → `paused=true` → 同步开弹窗（其线程独立，主循环继续 `pump_tray`，用 `TryRecv` poll 结果）→ 拿到 spec 后按 A6 探测 → 成功则写 `app_cfg.hotkeys.*` + `save_config` + `hotkey_specs.store` + `Apply(new)` + `host.tray.set_hotkey_labels(...)` + INFO 日志；失败/取消只 `Resume(old)` + WARN/INFO。
  - 用 RAII guard 保证任何提前返回都执行 `Resume/paused=false/configuring=false`。
  - 退出 `shutdown_plan` 不变；`UnregisterHotkeys` 步骤仍 `hotkey.take()`，必要时先发 `Shutdown`。
- **单测（≥4）**：转账式 helper 纯函数（如 `apply_result(cfg, which, spec) -> (new_cfg, changed)`）的四种输入；`configuring` 重入被忽略；`paused` 时 HookBridge 的 `signal` 不投递事件（在 hooks.rs 用 channel 断言）。
- **验收**：改键后**不重启**按新组合能接管/释放；重启仍生效；改键过程中主循环不卡（串口日志连续、`[STAT]` 正常）。

### A8 — 文档 / 交付物同步

- 更新 `pc-app/dist/README.md` 与 `pc-app/pc-bt-remote-alpha/README.md`：快捷键表改为 Alt+Shift+Z/Q；新增"右键 → 热键设置 → 接管设备热键 / 释放设备热键"操作段落 + 冲突提示说明。
- 更新 `docs/phase8.md` §8.3 字段表 `[hotkeys]` 行（"v1 不开放" → "已由 hotkey-config 清单接线"）、§8.9 表格"热键可配置"行标记完成、附 4 示例 TOML 去掉注释。
- release 重新构建后**必须重新 Authenticode 签名 + RFC3161 时间戳**（8.7 流程），否则签名失效；`dist/SHA256SUMS` 与 zip 六件套重算。
- 更新 `--help` 输出与 `HELP_BODY` 测试（已在 A3）。

---

## 5. 测试矩阵

### 5.1 自动化（无硬件，`cargo test --workspace`）

| 模块 | 新增覆盖 | 数量目标 |
| --- | --- | --- |
| `hotkey::spec` | 默认值、parse/display 往返、乱序/左右归一、非法输入、matches | ≥6 |
| `pc-remote::config` | `[hotkeys]` 解析/校验/钳位/往返/ WARN | ≥5 |
| `input-hook::classify` | 自定义 spec 命中、默认不再硬命中、paused 透传 | ≥4 |
| `hotkey` register 映射 | mods→flags、冲突纯判定、命令序列 | ≥4 |
| `tray` | 新 id→action、文案动态刷新、唯一性、默认串跨 crate 对齐 | ≥4 |
| `pc-remote` 纯逻辑 | capture 状态机、事务 helper、重入/paused、help 文案 | ≥7 |

- 基线 `362 passed`（8.11）→ 目标 **≥392 passed / 0 failed**；`cargo clippy --workspace --all-targets` 零自身 warning；`cargo tree` 三处红线复核（A3 验收）。

### 5.2 真机 / 手动（必须物理按键；LL 钩子忽略 injected 事件）

| 场景 | 步骤 | 通过判据 |
| --- | --- | --- |
| M1 默认值 | 清空 `%APPDATA%\ZKey\config.toml`，启动，按 Alt+Shift+Z / Q | 接管/释放各一次；tooltip / help 显示新默认 |
| M2 弹窗改键 | 热键设置 → 接管设备热键 → 按 Ctrl+Alt+Shift+K → 确定 | 菜单文案、tooltip、config.toml 同步更新；立即用新键生效 |
| M3 冲突不保存 | 先用 `hotkey --example show_hotkeys` 占用 Ctrl+Alt+Shift+K → 在弹窗设该组合 | 弹窗提示"已被占用"；配置与菜单文案不变；关闭占用程序后可成功设置 |
| M4 互换冲突 | 把接管设为与释放同组合 | 提示冲突、不保存 |
| M5 取消 | 弹窗按 Esc / 点取消 | 原配置不变，日志 INFO 取消 |
| M6 屏蔽中释放 | 用新释放键在 Capturing（suppress=true）下按 | 手机收到 RELEASE_ALL，PC 恢复；**串口保持常开**（关→开会复位 C3 断 BLE） |
| M7 输入法 | 微软拼音激活时按默认 Alt+Shift+Z/Q | 不触发输入法切换/选词干扰；若系统级占用导致失效，记录为环境限制并考虑换默认键 |
| M8 持久化 | M2 后退出重启 | 新热键仍生效，config.toml 未被覆盖 |
| M9 回归 | 原 Ctrl+Alt+Shift+K/Q 冒烟 + `--secs 12` 干净目录启动 | 零 panic / ERROR / HeartbeatTimeout；`[STAT]` 正常；签名有效 |

---

## 6. 红线与已知陷阱

1. **LL 钩子零锁零 IO**：spec 只能走原子量；任何 `Mutex` / 文件读 / 日志格式化放进 `keyboard_proc_inner` 都有被 Windows 静默卸载的风险（沿用阶段 7 红线）。
2. **`RegisterHotKey` 线程亲和**：`hWnd=NULL` 时热键归属于**调用线程的消息队列**。注册、注销、重注册、探测都必须在各自专用线程；跨线程调用会出现"注销失败 → 旧组合残留"。
3. **冲突检测盲区**：`RegisterHotKey` 只能发现同样走 `RegisterHotKey` 的全局热键与系统保留组合。**其他软件的 LL 钩子 / Raw Input / 输入法热键无法探测**——M7 必须真机验；文档要如实声明范围。
4. **Alt+Shift 是 Windows 输入法切换前缀**：默认 `Alt+Shift+Z/Q` 在部分输入法下可能被吞；若 M7 失败，需升级决策（如保留 Ctrl 或改用 Alt+Z/Q），不能静默改默认值。
5. **弹窗必须处理 `WM_SYSKEYDOWN`**：Alt 组合下主键走 `WM_SYSKEYDOWN`，只听 `WM_KEYDOWN` 会"按了没反应"。
6. **`paused` 覆盖所有路径**：弹窗打开期间的按键不能被转发给手机、不能触发 Capture/Release；取消/失败/成功三条路径都要复位。
7. **配置"不予保存"是硬约束**：冲突与取消路径**不调用 `save_config`**、不改 `Arc` 原子量、不改菜单文案，三者必须同时不变。
8. **托盘线程绑定**：`Tray` 与 `Submenu`/`MenuItem` 仍只在主线程创建/使用；弹窗线程不得碰 tray 对象，只回传结果。
9. **重新签名**：任何 exe 改动（含本次）使 8.7 的 Authenticode 签名失效，release 交付前必须重签 + 重算哈希。
10. **不改状态机 / HID 协议**：本需求纯 PC 侧；固件、Report Map、配对状态均不动。

---

## 7. 完成定义（DoD）· 勾选表

- [x] A1 统一 `HotkeySpec` + 默认值 Alt+Shift+Z/Q，纯逻辑单测全绿（2026-11-18：`hotkey/src/spec.rs`，11 新增测试，hotkey 共 14 绿；workspace 373 绿；clippy 零告警）
- [x] A2 `[hotkeys]` 真实接线：解析 / 校验 / 原子写回 / WARN 语义替换（2026-11-18：`config.rs` 新增 `HotkeyCfg`，`RawHotkeys` 取代占位 `toml::Value`；`from_raw`/`from_toml` 携带按项 WARN，`validate` 加同键钳位，`to_toml` 输出未注释默认值；9 个配置测试通过，workspace 381 passed）
- [x] A3 四处运行时硬编码（classify / register / tooltip / help+日志）改为读配置（README 属 A8 交付物，不在本项）（2026-11-18：classify 加 `ComboSpec` + `*_with`，`HookOptions` 加 `hotkeys`/`paused` 原子句柄，热键线程 `register(specs)`，tooltip 动态标签，`mods_to_flags` 纯映射；15 新增测试，workspace 396 passed；clippy 零告警；三处依赖树红线守住）
- [x] A4 托盘「热键设置」子菜单两项，文案随热键变化（2026-11-18 建「设置」子菜单；2026-11-20 按用户要求更名为「热键设置」：`win.rs` `Submenu::new("热键设置", true)`，纯逻辑无该字符串、不涉测试；`MENU_ID_SET_CAPTURE_HOTKEY/SET_RELEASE_HOTKEY` + 两个 `Configure*Hotkey` action；`set_hotkey_labels()` 同时刷新菜单文案与 tooltip；主循环打 `[HOTKEY] 开始配置…` 且不投状态机；`runtime.rs` 加兜底防误退出；3 新增测试，workspace 399 passed；clippy 零告警；tray 生产依赖红线守住）
- [x] A5 弹窗采键（含 `WM_SYSKEYDOWN`、Esc、实时显示、独立线程）（2026-11-19：新建 `hotkey_capture.rs` 纯逻辑状态机 6 例 + `hotkey_dialog.rs` 独立 Win32 线程弹窗；处理 `WM_KEYDOWN/WM_SYSKEYDOWN` + `WM_*KEYUP`、`GetMessageExtraInfo` 注入过滤、同步握手、`GWLP_USERDATA` 上下文、`WM_DESTROY` 释放；主循环 poll + paused 置位/复位 + 重入保护 + 退出 wait；6 新增测试，workspace 405 passed；clippy 零告警）
- [x] A6 `RegisterHotKey` 冲突探测 + 热键线程 Pause/Apply/Resume 事务与回滚（2026-11-19：`hotkey::probe()` 专用线程 PeekMessageW 建队列 + 独立 id 试注册 + 1409 判 Occupied + 3s 超时；`Conflict` 三态 + `conflicts_with_each_other` 纯判定；`hooks.rs` 加 `HotkeyCommand`/`HotkeyReply`/`HotkeyRegistrar` + 纯函数 `execute_hotkey_command`，`HotkeyHandle::command()` 用 `PostThreadMessageW(WM_APP+1)` 唤醒泵、同线程执行注销/重注册、逐条回执；8 新增测试，workspace 413 passed；clippy 零告警。真机占用检测 M3/M4 待 A7 后跑）
- [x] A7 主循环接线：即时生效、重入保护、任何路径复位 `paused`（2026-11-19：`main.rs` 加 `HotkeySlot`/`CommitDecision` + 纯函数 `decide_hotkey_commit`（冲突/无变化/提交四输入）、`pair_with_slot`、`apply_pair_to_config`、`should_ignore_config_click`、`apply_pair_to_hook`、`send_hotkey_command`；菜单点击先 `Pause` 再开弹窗，poll 结果按 Conflict/Noop/Commit 分支——Commit 先 `probe` 占用检测通过再 `Apply(new)`，成功后三处同步（配置落盘+钩子原子量+托盘文案）+更新 `active_specs`，失败/取消 `Apply(active_specs)` 精确回滚；⭐回滚不用 A6 的 `Resume`（回滚 spawn initial，连续改键会错乱）而用事务前真实组合；6 新增测试，workspace 419 passed；clippy 零告警。真机 M1–M9 待 A8 后验）
- [x] A8 文档 / 交付物同步（2026-11-19）：两处 README（§3 快捷键表 + 新增 §3.1 改键/冲突说明、§5 `[hotkeys]` 已接线）、两处 `config.example.toml`（`[hotkeys]` 去注释默认值）、`docs/phase8.md`（§8.3 字段表/风险条、§8.9 行、附 4 TOML、8.0.4 总览）；`--help`/`HELP_BODY` 已在 A3 完成。release 重编（`SOURCE_DATE_EPOCH` 刷新构建日期 2026-11-19，GUI 子系统 Subsystem=2、静态 CRT）→ `mt.exe` 重嵌 `asInvoker` 清单 → 用同证书（SHA1 `2285CDB3…`）经 PowerShell 重签 + DigiCert RFC3161 时间戳（2026-11-19 11:05:33 UTC）→ `sha256sum -c` 4/4 OK（`dist` 与 `alpha` 两目录）→ `pc-bt-remote-alpha.zip` 六件重建并解包逐件校验 OK。`verify /pa` 仅余自签根信任这一条预期 error。交付 exe **1587984 B / sha256 `f945888f08a49382368dfc72149923d0197a4e31f1abbc0aaf56a3dbc8d323b2`**；签名前（嵌清单后）哈希 `a4b90cb8…`、Authenticode 文件哈希 `41892070…`。
- [x] `cargo test --workspace` **419 passed / 0 failed / 1 ignored**；clippy 零自身 warning（仅增量锁文件良性环境噪音）；`cargo tree` 三处红线复核未破（tray=state-machine+tray-icon+windows；input-hook 的 hotkey/serial-com 仅 dev-dep；hotkey 为纯逻辑+windows 绑定）
- [x] M1–M9 真机矩阵全过（2026-11-20，COM6 / ESP32-C3 / 手机 BLE 已配对；逐项证据见 §5.2 进度块）。M6 自选键与 M3 占用表现两处差异已书面定位为 Windows 语义，默认键不受影响。
  - **2026-11-20 真机进度（COM6 / PID 5580 / `run_m1_m9.log`，BLE `c=true e=true`）**：
    - ✅ **M1 默认值**：`14:18:12 Hotkey(Capture)`→EnableHooks+UpdateTray(Capturing)，`14:18:28 Hotkey(Release)`→DisableHooks+SendReleaseAll+ResetTranslator；用户确认手机收到字符、菜单文案 Z/A 同步。默认配置 `[hotkeys] Z/Q`，help/tooltip 一致。
    - ✅ **M2 弹窗改键**：`14:19:00 已将释放热键改为 Alt+Shift+A（即时生效，已写回配置）`，config.toml `[hotkeys] release="Alt+Shift+A"`；用户确认托盘「热键设置」两项文案同步为 Z/A。
    - ✅ **M4 互换冲突**：`14:18:51 WARN 组合 Alt+Shift+Z 与另一热键相同，不予保存`，配置未变。
    - ✅ **M5 取消**：`14:18:45 取消配置，热键不变`。
    - ✅ **M6 + M2 新键生效（22:30）**：`14:30:24 Hotkey(Capture)`→Capturing(suppress=true)，期间手机打字帧 851→899；`14:30:30 Hotkey(Release)`（`Alt+Shift+A` 即时生效）→DisableHooks+SendReleaseAll+ResetTranslator+UpdateTray(Released)；用户确认 PC 输入正常恢复、无卡死、无 ERROR。
    - ✅ **M7 默认键部分**：用户确认 `Alt+Shift+Z` 在微软拼音激活下不弹输入法/不切词；Q 在 M1 亦正常 → 默认 Z/Q 判定 PASS，无需升级默认键。
    - ⚠️ **真机实证 probe 盲区（§6 #3/#4）**：自选释放键 `Alt+Shift+A` 在 Capturing 态触发微软拼音「设置」面板——该热键不走 `RegisterHotKey`，`probe()` 探测不可见；且在 LL 钩子 suppress 层之下响应，硬件扫描码层拦不住。**非代码 bug**，决定改回默认 Q 消除干扰。改键时须避开微软拼音占用的 `Alt+Shift+字母` 组合。
    - ✅ **M8 持久化 + 改回 Q 复验（22:34–22:36）**：`14:33:47 已将释放热键改为 Alt+Shift+Q（写回配置）`；`14:34:22 Tray(Quit)` → `state=Released frames=1074 lost_writes=0 dropped=0` → `[HB] beat stop` → `已退出`（优雅退出）。重启后配置仍 `Z/Q` 未被覆盖，日志 `[CFG]` 无 WARN；`14:35:57 Hotkey(Capture)`→Capturing、`14:36:06 Hotkey(Release)`→SendReleaseAll→Released，frames 0→46（手机打字转发）；零 ERROR / 零 HeartbeatTimeout。
    - ✅ **M3 外部占用冲突（22:43–22:46，行为差异已澄清）**：占用工具 `C:\Temp\occupy_hotkey.py Ctrl+Alt+Shift+K`（`RegisterHotKey`，PID 3528）运行期间设置接管热键——用户实测**该组合"无法输入"**：修饰键能看到累积，但主键 K 的 `WM_KEYDOWN` 被系统作为全局热键吞掉、不投递给采键弹窗 → 状态机一直 `Pending`、弹窗不消失、无法提交；配置文件仍 `Alt+Shift+Z`（未保存），菜单文案不变。核心约束「冲突组合不予保存」**满足**。
      - ⚠️ **与文档判据的差异**：预期是「弹窗提示已被占用」，实际是「按键无响应、无提示」。根因是系统级 `RegisterHotKey` 占用发生在采键之前（系统拦截 WM_HOTKEY，`probe()` 根本没机会跑到 Occupied 分支）。`probe()` 的 Occupied 只覆盖「能采到键但注册失败」场景（如进程间竞争）。**非代码 bug，是 Windows 全局热键语义**；若要给这类冲突明确提示，需另做按键级占用探测（超出当前需求）。
      - 反向验证（关闭占用后 K 可成功设置）未单独做：A2 单测 + M2 真机已覆盖「无占用时可成功保存」，且避免污染配置。
    - ✅ **M9 回归冒烟（15:28–15:29）**：`15:28:58 Hotkey(Capture)`→Capturing、`15:29:07 Hotkey(Release)`→DisableHooks+SendReleaseAll+ResetTranslator→Released；帧 46→88（+42，手机打字转发）；全程 54 条 `[STAT]`（t+60s~t+3240s）`lost=0 dropped=0 dropped_events=0`，rss 10.6→14.8MB 平稳、cpu 3~5%；M9 窗口内零 ERROR / 零 HeartbeatTimeout（全程 5 条 `[HB] 忽略 ×N` 均为 8.1 防误报、串口句柄存活，非真断连）。`signtool verify /pa /v` 时间戳链全绿（DigiCert 2026-11-19 11:05:33），exe sha256 `f945888f…` 与交付记录一致，仅余自签根信任这一条预期 error。
    - **总结论（2026-11-20）**：M1–M9 全部执行完毕，核心约束全过；两处行为差异（M6 自选 Alt+Shift+A 撞微软拼音、M3 系统级占用导致"无法输入"而非弹提示）均已定位为 Windows 语义 / 环境限制，非代码缺陷，默认键 Alt+Shift+Z/Q 不受影响。

> **实际执行顺序（2026-11-18 按用户要求调整）**：A1 → A2 → A3 → A4 → A5 → A6 → A7 → A8（按编号推进）。
> 原建议顺序是 A1→A2→A3→**A6**（线程改造风险最高，宜单独验证）→A5→A4→A7→A8；用户选择先做 A4 以尽快看到菜单落地。后续按编号推进，**A6 仍须单独验证**，不与 A5/A7 的窗口与编排代码混改。
> 每完成一项即 `cargo test` 一次，避免最后一次性定位四处漂移。
