//! Number formats shared by the reports, following Apple's output.

/// "12.266 Mbps", "1.243 Gbps", "512.000 Kbps".
pub fn rate(bps: f64) -> String {
    if bps >= 1e9 {
        format!("{:.3} Gbps", bps / 1e9)
    } else if bps >= 1e6 || bps == 0.0 {
        format!("{:.3} Mbps", bps / 1e6)
    } else {
        format!("{:.3} Kbps", bps / 1e3)
    }
}

/// "869.565 milliseconds", or "1.134 seconds" from one second on.
pub fn latency(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.3} seconds", ms / 1000.0)
    } else {
        format!("{ms:.3} milliseconds")
    }
}

/// RPM as Apple prints it: truncated, not rounded.
pub fn rpm(value: f64) -> u64 {
    if value.is_finite() && value > 0.0 {
        value as u64
    } else {
        0
    }
}

/// "46.497 MB" (decimal units).
pub fn bytes(n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.3} GB", n / 1e9)
    } else {
        format!("{:.3} MB", n / 1e6)
    }
}

/// Short form for the footer: "310 MB", "2.1 GB".
pub fn bytes_short(n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.1} GB", n / 1e9)
    } else {
        format!("{:.0} MB", (n / 1e6).max(1.0))
    }
}

/// Apple's rating of an RPM value (from its framework: Low up to 200,
/// Medium up to 1000, High above).
pub fn apple_rating(rpm_value: f64) -> &'static str {
    match rpm(rpm_value) {
        0..=200 => "Low",
        201..=1000 => "Medium",
        _ => "High",
    }
}

/// The draft's categories (§1.2): "300 RPM or worse" is Poor, 1000 RPM is
/// Good, and 6000 RPM "or better" is Excellent.
pub fn draft_category(rpm_value: f64) -> &'static str {
    match rpm(rpm_value) {
        0..=300 => "Poor",
        301..=999 => "Fair",
        1000..=5999 => "Good",
        _ => "Excellent",
    }
}

/// Wraps `text` at `width` columns. The first line starts with `first`, the
/// others with `rest` (usually spaces of the same width).
pub fn wrap(text: &str, width: usize, first: &str, rest: &str) -> String {
    let mut out = String::new();
    let mut line = String::from(first);
    let mut line_has_word = false;
    for word in text.split_whitespace() {
        if line_has_word && line.chars().count() + 1 + word.chars().count() > width {
            out.push_str(line.trim_end());
            out.push('\n');
            line = String::from(rest);
            line_has_word = false;
        }
        if line_has_word {
            line.push(' ');
        }
        line.push_str(word);
        line_has_word = true;
    }
    out.push_str(line.trim_end());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_like_apple() {
        assert_eq!(rate(12_266_000.0), "12.266 Mbps");
        assert_eq!(rate(1_243_000_000.0), "1.243 Gbps");
        assert_eq!(rate(512_000.0), "512.000 Kbps");
        assert_eq!(rate(0.0), "0.000 Mbps");
    }

    #[test]
    fn latencies_like_apple() {
        assert_eq!(latency(869.565), "869.565 milliseconds");
        assert_eq!(latency(1134.0), "1.134 seconds");
        assert_eq!(rpm(69.99), 69);
        assert_eq!(rpm(f64::INFINITY), 0);
    }

    #[test]
    fn ratings() {
        assert_eq!(apple_rating(200.9), "Low");
        assert_eq!(apple_rating(201.0), "Medium");
        assert_eq!(apple_rating(1000.5), "Medium");
        assert_eq!(apple_rating(1001.0), "High");
        assert_eq!(draft_category(299.0), "Poor");
        assert_eq!(draft_category(300.0), "Poor");
        assert_eq!(draft_category(301.0), "Fair");
        assert_eq!(draft_category(999.0), "Fair");
        assert_eq!(draft_category(1000.0), "Good");
        assert_eq!(draft_category(6000.0), "Excellent");
    }

    #[test]
    fn wraps_words_with_indents() {
        let text = "one two three four five six";
        assert_eq!(wrap(text, 10, "", ""), "one two\nthree four\nfive six");
        assert_eq!(
            wrap(text, 14, "1. ", "   "),
            "1. one two\n   three four\n   five six"
        );
        assert_eq!(
            wrap("averyveryverylongword", 5, "", ""),
            "averyveryverylongword"
        );
        assert_eq!(wrap("", 10, "- ", "  "), "-");
    }

    #[test]
    fn byte_formats() {
        assert_eq!(bytes(46_497_000), "46.497 MB");
        assert_eq!(bytes(2_100_000_000), "2.100 GB");
        assert_eq!(bytes_short(310_400_000), "310 MB");
        assert_eq!(bytes_short(2_150_000_000), "2.1 GB");
        assert_eq!(bytes_short(10), "1 MB");
    }
}
