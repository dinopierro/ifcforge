// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The current time as ISO 8601, for the headers of new files.

/// `YYYY-MM-DDThh:mm:ss` (UTC) from seconds since 1970.
#[cfg_attr(all(target_family = "wasm", target_os = "unknown"), allow(dead_code))]
pub(crate) fn iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// Now, where the platform has a clock (not WebAssembly without a host).
pub(crate) fn now_iso8601() -> Option<String> {
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        Some(iso8601(secs))
    }
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::iso8601(0), "1970-01-01T00:00:00");
        assert_eq!(super::iso8601(951_782_400), "2000-02-29T00:00:00");
        assert_eq!(super::iso8601(1_796_947_199), "2026-12-10T23:59:59");
    }
}
