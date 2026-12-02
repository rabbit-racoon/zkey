//! 8.6：把「构建日期」在编译期注入 `--version` 与启动横幅。
//!
//! 刻意只用标准库：不引 `chrono`/`vergen`（会扩大依赖面，且与 8.3 的「serde/toml 只在
//! pc-remote」红线无关但会拖慢离线构建）。算法是 Howard Hinnant 的 `civil_from_days`
//! （Unix 天数 → 公历年月日，UTC），跨平台、无时区依赖。
//!
//! `SOURCE_DATE_EPOCH` 若存在则优先采用，便于将来做可复现构建。

use std::time::{SystemTime, UNIX_EPOCH};

/// 天数（自 1970-01-01，UTC）→ `(year, month, day)`。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = mp + if mp < 10 { 3 } else { -9 }; // [1, 12]
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

fn build_date() -> String {
    let secs: i64 = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        });
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

fn main() {
    println!("cargo:rustc-env=BUILD_DATE={}", build_date());
    // 只依赖 build.rs 自身；改源码不会刷新日期（避免每次增量编译都让 bin 重链）。
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_epochs_map_to_utc_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(1), (1970, 1, 2));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }
}
