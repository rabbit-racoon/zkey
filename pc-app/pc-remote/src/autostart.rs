//! # 8.3：开机自启（仅 `HKCU\...\Run`，无需管理员）
//!
//! 托盘「开机自启」勾选项的 Windows 绑定层。刻意**不写 HKLM、不请求提权**：只作用于
//! 当前用户，卸载/关闭开关时删除同名值即可。
//!
//! ⚠️ 注册表才是「当前是否自启」的**事实来源**：用户可能用任务管理器/其它工具删掉 Run 值，
//! 所以 `pc-remote` 启动时读 `is_enabled()` 同步菜单勾选，而不是盲信 `config.toml`。

use std::path::Path;

#[cfg(windows)]
mod imp {
    use super::Path;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, REG_SZ,
    };

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "ZKey";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn p(s: &[u16]) -> PCWSTR {
        PCWSTR::from_raw(s.as_ptr())
    }

    /// 打开（必要时创建）Run 键。返回的 HKEY 必须由调用方 `RegCloseKey`。
    ///
    /// 用 `RegCreateKeyW` 而不是 `RegCreateKeyExW`：后者在 windows 0.58 里被
    /// `Win32_Security` feature gate（只为传一个 `None` 安全描述符不值得多引一个特性）。
    /// Run 键本来就在 HKCU 下、当前用户可写，无需提权。
    unsafe fn open_run() -> Result<HKEY, String> {
        let sub = wide(RUN_SUBKEY);
        let mut key = HKEY::default();
        let rc = RegCreateKeyW(HKEY_CURRENT_USER, p(&sub), &mut key);
        if rc != ERROR_SUCCESS {
            return Err(format!("RegCreateKeyW 失败（code={}）", rc.0));
        }
        if key.is_invalid() {
            return Err("RegCreateKeyW 返回无效句柄".to_string());
        }
        Ok(key)
    }

    /// 查询 Run 值是否存在（不读取内容）。
    pub fn is_enabled() -> Result<bool, String> {
        unsafe {
            let key = open_run()?;
            let name = wide(VALUE_NAME);
            let mut size: u32 = 0;
            let rc = RegQueryValueExW(key, p(&name), None, None, None, Some(&mut size));
            let _ = RegCloseKey(key);
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(false);
            }
            if rc != ERROR_SUCCESS {
                return Err(format!("RegQueryValueExW 失败（code={}）", rc.0));
            }
            Ok(size > 0)
        }
    }

    /// 写入（`on=true`，值为 `"<exe>"`）/ 删除（`on=false`）Run 值。
    pub fn set_enabled(on: bool, exe: &Path) -> Result<(), String> {
        unsafe {
            let key = open_run()?;
            let name = wide(VALUE_NAME);
            let rc = if on {
                // 带引号包住路径，兼容含空格的安装目录；REG_SZ 需含 UTF-16 NUL 结尾。
                let cmd = format!("\"{}\"", exe.display());
                let data = wide(&cmd);
                let bytes = std::slice::from_raw_parts(
                    data.as_ptr() as *const u8,
                    data.len() * std::mem::size_of::<u16>(),
                );
                RegSetValueExW(key, p(&name), 0, REG_SZ, Some(bytes))
            } else {
                let r = RegDeleteValueW(key, p(&name));
                if r == ERROR_FILE_NOT_FOUND {
                    ERROR_SUCCESS // 本来就没这个键 = 已经是关闭状态
                } else {
                    r
                }
            };
            let _ = RegCloseKey(key);
            if rc != ERROR_SUCCESS {
                return Err(format!(
                    "{} 失败（code={}）",
                    if on { "RegSetValueExW" } else { "RegDeleteValueW" },
                    rc.0
                ));
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use imp::{is_enabled, set_enabled};

/// 非 Windows 平台不提供注册表实现（保持 `cargo check` 不炸，8.3 的真机行为只在 Windows）。
#[cfg(not(windows))]
pub fn is_enabled() -> Result<bool, String> {
    Err("开机自启仅在 Windows 可用".to_string())
}

#[cfg(not(windows))]
pub fn set_enabled(_on: bool, _exe: &Path) -> Result<(), String> {
    Err("开机自启仅在 Windows 可用".to_string())
}
