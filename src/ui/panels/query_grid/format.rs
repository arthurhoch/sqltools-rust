use crate::{oracle::Cell, workspace::grid::GridSettings};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::borrow::Cow;

pub(in crate::ui::panels) fn display<'a>(
    prefs: &'a GridSettings,
    cell: &'a Cell,
    kind: &str,
) -> Cow<'a, str> {
    let value = cell.text();
    let m = &prefs.masks;
    match cell {
        Cell::Null => return Cow::Borrowed(&prefs.null),
        Cell::Number(_) if !m.number.is_empty() => {
            if let Some(text) = number(value, &m.number) {
                return Cow::Owned(text);
            }
        }
        Cell::Binary(_) if prefs.show_hex => {
            let width = prefs.hex_bytes.clamp(1, 512);
            let n = (width * prefs.lines.clamp(1, 16)).div_ceil(3) * 4;
            if let Ok(bytes) = STANDARD.decode(&value.as_bytes()[..value.len().min(n)]) {
                let mut out = String::new();
                for (i, b) in bytes
                    .iter()
                    .take(width * prefs.lines.clamp(1, 16))
                    .enumerate()
                {
                    use std::fmt::Write;
                    if i > 0 {
                        out.push(if i % width == 0 { '\n' } else { ' ' });
                    }
                    let _ = write!(out, "{b:02X}");
                }
                return Cow::Owned(out);
            }
        }
        Cell::Text(_)
            if !m.date.is_empty()
                || !m.time.is_empty()
                || !m.timestamp.is_empty()
                || !m.timestamp_tz.is_empty() =>
        {
            let mask = match kind {
                "DATE" => &m.date,
                "TIME" => &m.time,
                s if s.starts_with("TIMESTAMP")
                    && (s.contains("TZ") || s.contains("TIME ZONE")) =>
                {
                    &m.timestamp_tz
                }
                s if s.starts_with("TIMESTAMP") => &m.timestamp,
                _ => "",
            };
            if !mask.is_empty()
                && let Some(text) = temporal(value, mask)
            {
                return Cow::Owned(text);
            }
        }
        _ => {}
    }
    // Keep the original single-line budget when sampling and painting cells.
    let lines = prefs.lines.clamp(1, 16);
    let value = &value[..value.floor_char_boundary(value.len().min(300 * lines))];
    let end = value
        .match_indices('\n')
        .nth(lines - 1)
        .map_or(value.len(), |(i, _)| i);
    Cow::Borrowed(value[..end].trim_end_matches('\r'))
}

// The driver emits ISO fields. Never synthesize a timezone for an unzoned DATE.
fn temporal(value: &str, mask: &str) -> Option<String> {
    if !value.is_ascii() {
        return None;
    }
    let time_only = value.as_bytes().get(2) == Some(&b':');
    let offset = if time_only { 0 } else { 11 };
    let clock = value.get(offset..offset + 8)?;
    if clock.as_bytes()[2] != b':' || clock.as_bytes()[5] != b':' {
        return None;
    }
    let hour = clock[..2].parse::<u8>().ok()?;
    let fraction = value[offset + 8..]
        .trim_start_matches('.')
        .trim_end_matches('Z');
    let mut padded = String::from(fraction);
    padded.push_str("000000000");
    let mut out = String::new();
    let upper = mask.to_ascii_uppercase();
    let mut rem = upper.as_str();
    while !rem.is_empty() {
        let token = [
            "HH24", "HH12", "YYYY", "MONTH", "MON", "TZH", "TZM", "YY", "MM", "DD", "HH", "MI",
            "SS", "FF", "AM", "PM",
        ]
        .into_iter()
        .find(|s| rem.starts_with(s));
        let Some(token) = token else {
            let ch = mask[mask.len() - rem.len()..].chars().next()?;
            if ch == '"' {
                let literal = &mask[mask.len() - rem.len() + 1..];
                let end = literal.find('"')?;
                out.push_str(&literal[..end]);
                rem = &rem[end + 2..];
            } else {
                if ch.is_ascii_alphabetic() {
                    return None;
                }
                out.push(ch);
                rem = &rem[ch.len_utf8()..];
            }
            continue;
        };
        rem = &rem[token.len()..];
        match token {
            "YYYY" | "YY" | "MM" | "DD" | "MON" | "MONTH" if time_only => return None,
            "YYYY" => out.push_str(&value[..4]),
            "YY" => out.push_str(&value[2..4]),
            "MM" => out.push_str(&value[5..7]),
            "DD" => out.push_str(value.get(8..10)?),
            "MON" | "MONTH" => {
                let month = value[5..7].parse::<usize>().ok()?;
                let name = *MONTHS.get(month.checked_sub(1)?)?;
                out.push_str(&if token == "MON" { &name[..3] } else { name }.to_uppercase());
            }
            "HH24" => out.push_str(&clock[..2]),
            "HH" | "HH12" => out.push_str(&format!("{:02}", (hour + 11) % 12 + 1)),
            "AM" | "PM" => out.push_str(if hour < 12 { "AM" } else { "PM" }),
            "MI" => out.push_str(&clock[3..5]),
            "SS" => out.push_str(&clock[6..8]),
            "FF" => {
                let precision = if let Some(d @ b'1'..=b'9') = rem.bytes().next() {
                    rem = &rem[1..];
                    usize::from(d - b'0')
                } else {
                    9
                };
                out.push_str(&padded[..precision]);
            }
            "TZH" | "TZM" if value.ends_with('Z') => {
                out.push_str(if token == "TZH" { "+00" } else { "00" })
            }
            _ => return None,
        }
    }
    Some(out)
}

pub(in crate::ui::panels) const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

// Work in decimal digits so even 38-digit Oracle numbers keep their precision.
fn number(value: &str, mask: &str) -> Option<String> {
    let model = mask.to_ascii_uppercase();
    let model = model.strip_prefix("FM").unwrap_or(&model);
    let (integer, decimal) = model.split_once(['D', '.']).unwrap_or((model, ""));
    if !integer.contains(['9', '0'])
        || !integer.chars().all(|c| matches!(c, '9' | '0' | ',' | 'G'))
        || !decimal.chars().all(|c| matches!(c, '9' | '0'))
        || decimal.len() > 38
    {
        return None;
    }
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if !whole
        .bytes()
        .chain(fraction.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut digits = whole.to_owned();
    if digits.is_empty() {
        digits.push('0');
    }
    digits.push_str(&fraction[..fraction.len().min(decimal.len())]);
    let mut buf = digits.into_bytes();
    buf.resize(
        buf.len() + decimal.len().saturating_sub(fraction.len()),
        b'0',
    );
    if fraction
        .as_bytes()
        .get(decimal.len())
        .is_some_and(|b| *b >= b'5')
    {
        let mut carry = true;
        for b in buf.iter_mut().rev() {
            if *b == b'9' {
                *b = b'0'
            } else {
                *b += 1;
                carry = false;
                break;
            }
        }
        if carry {
            buf.insert(0, b'1');
        }
    }
    let digits = String::from_utf8(buf).ok()?;
    let (whole, fraction) = digits.split_at(digits.len() - decimal.len());
    let padded = format!(
        "{whole:0>width$}",
        width = integer.matches('0').count().min(128)
    );
    let mut out = String::new();
    if value.starts_with('-') {
        out.push('-');
    }
    for (i, ch) in padded.char_indices() {
        if i > 0 && (padded.len() - i).is_multiple_of(3) && integer.contains([',', 'G']) {
            out.push(',');
        }
        out.push(ch);
    }
    let required = decimal.rfind('0').map_or(0, |i| i + 1);
    let len = fraction.trim_end_matches('0').len().max(required);
    if len > 0 {
        out.push('.');
        out.push_str(&fraction[..len]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_budget_scales_with_visible_lines_and_keeps_utf8_intact() {
        let mut prefs = GridSettings::default();
        let value = Cell::Text(format!("{}🚀\n{}", "x".repeat(299), "y".repeat(5000)));
        let single = display(&prefs, &value, "VARCHAR2");
        assert_eq!(single.len(), 299);
        prefs.lines = 2;
        let two = display(&prefs, &value, "VARCHAR2");
        assert_eq!(two.len(), 600);
        assert!(two.contains("🚀\n"));
        assert_eq!(value.text().len(), 5304);
    }

    #[test]
    fn typed_formats_keep_precision_and_leave_raw_values_intact() {
        assert_eq!(
            number("-999999999999999999999.999", "FM999G990D00").unwrap(),
            "-1,000,000,000,000,000,000,000.00"
        );
        assert_eq!(number("0.1", "000.00").unwrap(), "000.10");
        assert_eq!(
            temporal(
                "2026-12-17T14:03:08.123456789Z",
                "DD/MM/YYYY HH24:MI:SS.FF3 TZH:TZM"
            )
            .unwrap(),
            "17/12/2026 14:03:08.123 +00:00"
        );
        assert!(temporal("2026-12-17T14:03:08", "TZH").is_none());
        assert!(temporal("14:03:08", "YYYY").is_none());
        let prefs = GridSettings {
            lines: 2,
            show_hex: true,
            hex_bytes: 2,
            ..Default::default()
        };
        let bin = Cell::Binary("AAEC/w==".into());
        assert_eq!(display(&prefs, &bin, "RAW"), "00 01\n02 FF");
        assert_eq!(bin.text(), "AAEC/w==");
        assert_eq!(
            display(&prefs, &Cell::Text("ação\nβ\n3".into()), "VARCHAR2"),
            "ação\nβ"
        );
    }
}
