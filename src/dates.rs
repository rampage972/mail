use chrono::{DateTime, Datelike, FixedOffset};

fn vietnam_time(raw: &str) -> Option<DateTime<FixedOffset>> {
    let parsed = DateTime::parse_from_rfc2822(raw)
        .or_else(|error| {
            raw.split_once(',')
                .map(|(_, date)| DateTime::parse_from_rfc2822(date.trim()))
                .unwrap_or(Err(error))
        })
        .ok()?;
    Some(parsed.with_timezone(&FixedOffset::east_opt(7 * 3600)?))
}

pub fn compact(raw: &str) -> String {
    vietnam_time(raw)
        .map(|date| date.format("%d/%m/%Y · %H:%M").to_string())
        .unwrap_or_else(|| "Không rõ ngày giờ".into())
}

pub fn full(raw: &str) -> String {
    let Some(date) = vietnam_time(raw) else {
        return "Không rõ ngày giờ".into();
    };
    let day = [
        "Thứ Hai",
        "Thứ Ba",
        "Thứ Tư",
        "Thứ Năm",
        "Thứ Sáu",
        "Thứ Bảy",
        "Chủ nhật",
    ][date.weekday().num_days_from_monday() as usize];
    format!(
        "{day}, {} lúc {} (giờ Việt Nam)",
        date.format("%d/%m/%Y"),
        date.format("%H:%M")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vietnamese_dates_accept_real_mail_headers_and_normalize_offsets() {
        let raw = "Tue, 1 Dec 2026 14:30:56 +0700 (ICT)";
        assert_eq!(compact(raw), "01/12/2026 · 14:30");
        assert_eq!(full(raw), "Thứ Ba, 01/12/2026 lúc 14:30 (giờ Việt Nam)");
        assert_eq!(
            compact("Tue, 1 Dec 2026 23:30:00 +0000"),
            "02/12/2026 · 06:30"
        );
        assert_eq!(compact("invalid"), "Không rõ ngày giờ");
    }
}
