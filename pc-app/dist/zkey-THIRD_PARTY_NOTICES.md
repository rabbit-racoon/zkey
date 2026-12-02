# 第三方依赖与许可证声明

`zkey.exe` 静态链接了下列 Rust crate 的代码，因此随交付包附本清单。
清单由 `cargo tree -p pc-remote --target x86_64-pc-windows-msvc --prefix none`
（**仅 Windows 目标实际参与构建的依赖**）与各 crate 发布包内 `Cargo.toml` 的 `license`
字段自动汇总，生成于阶段 8.6（2026-11-06）。

- 本项目自身的 8 个 workspace crate（`serial-protocol` / `hid-translator` / `state-machine` /
  `serial-com` / `input-hook` / `hotkey` / `tray` / `pc-remote`）属于本项目代码，不列入第三方。
- 外部依赖 **40 个**，许可证分布：`MIT OR Apache-2.0` 33、等价写法 `Apache-2.0 OR MIT` 3、
  `Apache-2.0 AND MIT` 1、`MIT` 1、`(MIT OR Apache-2.0) AND Unicode-3.0` 1、**`MPL-2.0` 1**。
- **无 GPL / LGPL / AGPL / SSPL 依赖**。绝大多数依赖为 MIT / Apache-2.0 双许可。
- 各许可证全文可在对应 crate 发布包（crates.io 或 `%USERPROFILE%\.cargo\registry\src\...\<crate>-<ver>\`）
  的 `LICENSE*` 文件中取得；Apache-2.0 与 MIT 全文亦可见 `https://www.apache.org/licenses/LICENSE-2.0`
  与 `https://opensource.org/licenses/MIT`。

## 需要特别注意的两项

| crate | 版本 | 许可证 | 说明 |
| --- | --- | --- | --- |
| `serialport` | 4.10.1 | **MPL-2.0** | 文件级弱 copyleft。本项目**未修改其源码**，仅通过 Cargo 依赖并使用其公开 API；按 MPL-2.0 要求，该 crate 对应版本的源码可从 `https://crates.io/crates/serialport/4.10.1` 获取。若你修改并重新分发 `serialport` 自身文件，须按 MPL-2.0 公开这些修改。 |
| `unicode-ident` | 1.0.27 | `(MIT OR Apache-2.0) AND Unicode-3.0` | 额外附带 Unicode-3.0 许可文本（发布包内 `LICENSE-UNICODE`）。 |

此外，Windows SDK 导入库与**静态链接的 MSVC C 运行库**由 Microsoft 提供，受 Visual Studio
/ Windows SDK 许可约束（本 exe 不依赖 VC++ Redistributable 运行时安装，见 `README.md` §0）。

## 完整清单（40 项）

| crate | 版本 | 许可证 |
| --- | --- | --- |
| `bitflags` | 2.13.2 | MIT OR Apache-2.0 |
| `cfg-if` | 1.0.5 | MIT OR Apache-2.0 |
| `crossbeam-channel` | 0.5.17 | MIT OR Apache-2.0 |
| `crossbeam-utils` | 0.8.23 | MIT OR Apache-2.0 |
| `dpi` | 0.1.2 | Apache-2.0 AND MIT |
| `equivalent` | 1.0.3 | Apache-2.0 OR MIT |
| `hashbrown` | 0.17.1 | MIT OR Apache-2.0 |
| `indexmap` | 2.14.2 | Apache-2.0 OR MIT |
| `keyboard-types` | 0.8.3 | MIT OR Apache-2.0 |
| `muda` | 0.21.2 | Apache-2.0 OR MIT |
| `once_cell` | 1.21.4 | MIT OR Apache-2.0 |
| `proc-macro2` | 1.0.107 | MIT OR Apache-2.0 |
| `quote` | 1.0.47 | MIT OR Apache-2.0 |
| `scopeguard` | 1.2.0 | MIT OR Apache-2.0 |
| `serde` | 1.0.229 | MIT OR Apache-2.0 |
| `serde_core` | 1.0.229 | MIT OR Apache-2.0 |
| `serde_derive` | 1.0.229 | MIT OR Apache-2.0 |
| `serde_spanned` | 0.6.9 | MIT OR Apache-2.0 |
| `serialport` | 4.10.1 | **MPL-2.0** |
| `syn` | 2.0.119 | MIT OR Apache-2.0 |
| `syn` | 3.0.9 | MIT OR Apache-2.0 |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 |
| `thiserror-impl` | 2.0.21 | MIT OR Apache-2.0 |
| `toml` | 0.8.2 | MIT OR Apache-2.0 |
| `toml_datetime` | 0.6.3 | MIT OR Apache-2.0 |
| `toml_edit` | 0.20.2 | MIT OR Apache-2.0 |
| `tray-icon` | 0.26.1 | MIT OR Apache-2.0 |
| `unicode-ident` | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| `windows` | 0.58.0 | MIT OR Apache-2.0 |
| `windows-core` | 0.58.0 | MIT OR Apache-2.0 |
| `windows-implement` | 0.58.0 | MIT OR Apache-2.0 |
| `windows-interface` | 0.58.0 | MIT OR Apache-2.0 |
| `windows-link` | 0.2.1 | MIT OR Apache-2.0 |
| `windows-result` | 0.2.0 | MIT OR Apache-2.0 |
| `windows-strings` | 0.1.0 | MIT OR Apache-2.0 |
| `windows-sys` | 0.52.0 | MIT OR Apache-2.0 |
| `windows-sys` | 0.61.2 | MIT OR Apache-2.0 |
| `windows-targets` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_x86_64_msvc` | 0.52.6 | MIT OR Apache-2.0 |
| `winnow` | 0.5.40 | MIT |

> `cargo tree` 中出现的 Linux / macOS 平台依赖（gtk、objc2、core-foundation 等）因目标过滤
> 不参与 Windows 构建，未列入本清单。
