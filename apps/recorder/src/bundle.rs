use std::sync::OnceLock;

use sha2::{Digest, Sha256};

pub const CONSENT_VERSION: &str = "1.0";
pub const DATA_GRANT: &str = include_str!("../assets/DATA_GRANT.txt");
pub const PRIVACY: &str = include_str!("../assets/PRIVACY.txt");
pub const THIRD_PARTY: &str = include_str!("../licenses/THIRD-PARTY.txt");

pub fn sha256_text(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

pub fn data_grant_sha256() -> String {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| sha256_text(DATA_GRANT)).clone()
}

pub fn privacy_sha256() -> String {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| sha256_text(PRIVACY)).clone()
}

pub fn human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn human_duration(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    if h > 0 {
        format!("{h} h {m:02} min")
    } else if m > 0 {
        format!("{m} min {sec:02} s")
    } else {
        format!("{sec} s")
    }
}

pub fn bundle_file_name(bundle_id: &str, created_at: u64) -> String {
    let short: String = bundle_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(created_at as i64, 0)
        .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH);
    format!("ferncove-{}-{}.zip", dt.format("%Y%m%d"), short)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_copy_matches_common_label_expectations() {
        assert_eq!(human_duration(5.0), "5 s");
        assert_eq!(human_duration(65.0), "1 min 05 s");
        assert_eq!(human_duration(3661.0), "1 h 01 min");
        assert_eq!(human_duration(-3.0), "0 s");
    }
}
