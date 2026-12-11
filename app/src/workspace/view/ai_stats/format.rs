//! Short display strings for money, token counts and durations.

pub fn money(usd: f64) -> String {
    if usd > 0. && usd < 0.01 {
        return "<$0.01".to_string();
    }
    if usd >= 1000. {
        return format!("${}", thousands(usd.round() as u64));
    }
    format!("${usd:.2}")
}

/// `2140` as `2,140`.
pub fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

pub fn optional_money(usd: Option<f64>) -> String {
    usd.map_or_else(|| "—".to_string(), money)
}

pub fn tokens(count: u64) -> String {
    let count = count as f64;
    let (value, suffix) = if count >= 1e9 {
        (count / 1e9, "B")
    } else if count >= 1e6 {
        (count / 1e6, "M")
    } else if count >= 1e3 {
        (count / 1e3, "K")
    } else {
        return format!("{count}");
    };
    if value >= 100. {
        format!("{value:.0}{suffix}")
    } else {
        format!("{value:.1}{suffix}")
    }
}

/// Two most significant units, e.g. `3d 23h`, `4h 14m`, `12m`, `45s`.
pub fn duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

pub fn ago(seconds: i64) -> String {
    if seconds < 60 {
        format!("{} s ago", seconds.max(0))
    } else {
        format!("{} ago", duration(seconds))
    }
}

/// `12 AM`, `6 AM`, `12 PM`, `11 PM`.
pub fn hour_label(hour: u32) -> String {
    let suffix = if hour < 12 { "AM" } else { "PM" };
    let display = match hour % 12 {
        0 => 12,
        other => other,
    };
    format!("{display} {suffix}")
}

pub fn percent(fraction: f64) -> String {
    format!("{:.0}%", (fraction * 100.).clamp(0., 100.))
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
