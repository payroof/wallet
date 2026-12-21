//! Exact amounts: parsing what a user typed into atomic units, showing atomic units, and
//! arithmetic on atomic decimal strings. No floating point anywhere.
//!
//! An *atomic* amount is a plain decimal string of the smallest unit (wei, or 1e-6 USDC).
//! A *display* amount is what people read: `1 234.5` with a narrow no-break space between
//! thousands and `.` as the decimal point, whatever the device language.
use num_bigint::BigUint;

/// The most decimals any asset may have.
pub const MAX_DECIMALS: u8 = 36;
/// The longest digit string the arithmetic accepts (a uint256 has 78).
const MAX_DIGITS: usize = 100;
/// Thousands separator of a displayed amount: a narrow no-break space, which no locale
/// reads as a decimal point.
const GROUP: char = '\u{202F}';

/// How a displayed amount is rounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    /// Toward zero: for what is held or available, never overstated.
    Down,
    /// Away from zero: for a maximum such as a fee limit.
    Up,
    /// To the nearest.
    Nearest,
}

impl Rounding {
    /// Parses `down`, `up` or `nearest`.
    pub fn from_name(name: &str) -> anyhow::Result<Self> {
        match name {
            "down" => Ok(Self::Down),
            "up" => Ok(Self::Up),
            "nearest" => Ok(Self::Nearest),
            _ => anyhow::bail!("unknown rounding"),
        }
    }
}

fn digits(text: &str) -> Option<BigUint> {
    (!text.is_empty() && text.len() <= MAX_DIGITS && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| BigUint::parse_bytes(text.as_bytes(), 10))
        .flatten()
}

/// Normalises what a user typed: surrounding space trimmed, the device's decimal separator
/// read as `.`, `.5` as `0.5`, `5.` as `5`.
pub fn user_input(value: &str, decimal_separator: &str) -> String {
    let mut text = value.trim().to_string();
    if !decimal_separator.is_empty() && decimal_separator != "." {
        text = text.replace(decimal_separator, ".");
    }
    if text.starts_with('.') {
        text.insert(0, '0');
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

/// A positive decimal amount as atomic units, exactly: at most `decimals` fraction digits
/// and at most a uint256.
pub fn parse(value: &str, decimals: u8) -> anyhow::Result<String> {
    anyhow::ensure!(decimals <= MAX_DECIMALS, "unsupported decimals");
    let decimals = usize::from(decimals);
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let plain = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    anyhow::ensure!(
        !whole.is_empty() && plain(whole) && plain(fraction) && fraction.len() <= decimals,
        "invalid amount"
    );
    let atomic = digits(&format!(
        "{whole}{fraction}{}",
        "0".repeat(decimals - fraction.len())
    ))
    .ok_or_else(|| anyhow::anyhow!("invalid amount"))?;
    anyhow::ensure!(atomic.bits() <= 256, "amount too large");
    anyhow::ensure!(atomic != BigUint::default(), "amount must be positive");
    Ok(atomic.to_string())
}

/// The exact decimal text of an atomic amount, trailing zeros trimmed. Anything that is not
/// a digit string, or has more than 36 decimals, is returned as given.
pub fn display(atomic: &str, decimals: u8) -> String {
    if decimals == 0
        || decimals > MAX_DECIMALS
        || !atomic.bytes().all(|b| b.is_ascii_digit())
        || atomic.is_empty()
    {
        return atomic.to_string();
    }
    let decimals = usize::from(decimals);
    let padded = format!(
        "{}{atomic}",
        "0".repeat((decimals + 1).saturating_sub(atomic.len()))
    );
    let (whole, fraction) = padded.split_at(padded.len() - decimals);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{fraction}")
    }
}

/// Decimals shown for an amount of this size: two from 1 000, four from 1, and four
/// significant digits below 1 (down to 0.00000001).
fn places(whole: &str, fraction: &str) -> usize {
    if whole.len() >= 4 {
        2
    } else if whole.bytes().any(|b| b != b'0') {
        4
    } else {
        (fraction.bytes().take_while(|b| *b == b'0').count() + 4).min(8)
    }
}

/// The wallet's one way of showing an amount: grouped, with as many decimals as its size
/// deserves, or exactly `fraction` of them. A nonzero amount too small to show is
/// `<0.00000001`. The exact value is always available through [`display`].
pub fn rounded(atomic: &str, decimals: u8, rounding: Rounding, fraction: Option<u8>) -> String {
    let full = display(atomic, decimals);
    if !full.bytes().all(|b| b.is_ascii_digit() || b == b'.') || full.is_empty() {
        return full;
    }
    let (whole, digits) = full.split_once('.').unwrap_or((&full, ""));
    let limit = fraction.map_or_else(|| places(whole, digits), usize::from);
    let kept = &digits[..limit.min(digits.len())];
    let rest = digits.get(limit..).unwrap_or("");
    let bump = match rounding {
        Rounding::Down => false,
        Rounding::Up => rest.bytes().any(|b| b != b'0'),
        Rounding::Nearest => rest.bytes().next().is_some_and(|b| b >= b'5'),
    };
    let mut all: Vec<u8> = whole.bytes().chain(kept.bytes()).collect();
    if bump {
        let mut carry = true;
        for byte in all.iter_mut().rev() {
            if *byte == b'9' {
                *byte = b'0';
            } else {
                *byte += 1;
                carry = false;
                break;
            }
        }
        if carry {
            all.insert(0, b'1');
        }
    }
    let split = all.len() - kept.len();
    let whole_text = String::from_utf8_lossy(&all[..split]).into_owned();
    let shown = String::from_utf8_lossy(&all[split..]);
    let shown = shown.trim_end_matches('0');
    if shown.is_empty()
        && whole_text.bytes().all(|b| b == b'0')
        && digits.bytes().any(|b| b != b'0')
    {
        return format!("<0.{}1", "0".repeat(limit.saturating_sub(1)));
    }
    let mut grouped = String::new();
    for (offset, character) in whole_text.chars().enumerate() {
        if offset > 0 && (whole_text.len() - offset).is_multiple_of(3) {
            grouped.push(GROUP);
        }
        grouped.push(character);
    }
    if shown.is_empty() {
        grouped
    } else {
        format!("{grouped}.{shown}")
    }
}

/// -1, 0 or 1; `None` when either is not a digit string.
pub fn compare(a: &str, b: &str) -> Option<i32> {
    Some(match digits(a)?.cmp(&digits(b)?) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    })
}

/// The sum of two digit strings.
pub fn add(a: &str, b: &str) -> Option<String> {
    Some((digits(a)? + digits(b)?).to_string())
}

/// The product of two digit strings.
pub fn multiply(a: &str, b: &str) -> Option<String> {
    Some((digits(a)? * digits(b)?).to_string())
}

/// The same atomic value with more decimals (zeros appended).
pub fn scaled(atomic: &str, from: u8, to: u8) -> String {
    if to > from && atomic.bytes().any(|b| b != b'0') {
        format!("{atomic}{}", "0".repeat(usize::from(to - from)))
    } else {
        atomic.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_amounts_become_exact_atomic_units() {
        assert_eq!(parse("1.5", 6).unwrap(), "1500000");
        assert_eq!(parse("0.000001", 6).unwrap(), "1");
        assert_eq!(parse("12", 0).unwrap(), "12");
        assert_eq!(parse("1.", 2).unwrap(), "100");
        assert_eq!(parse("007", 2).unwrap(), "700");
        for bad in [
            "",
            ".",
            "0",
            "0.0",
            "1.2.3",
            "-1",
            "1e3",
            "1,5",
            "1.0000001",
            " 1",
            "٣",
        ] {
            assert!(parse(bad, 6).is_err(), "{bad:?}");
        }
        assert!(parse("1", 37).is_err());
        let max = "115792089237316195423570985008687907853269984665640564039457584007913129639935";
        assert_eq!(parse(max, 0).unwrap(), max);
        assert!(parse(&format!("{max}0"), 0).is_err());
        assert!(
            parse(
                "115792089237316195423570985008687907853269984665640564039457584007913129639936",
                0
            )
            .is_err()
        );
    }

    #[test]
    fn user_input_follows_the_device_separator() {
        assert_eq!(user_input(" 1,5 ", ","), "1.5");
        assert_eq!(user_input(".5", "."), "0.5");
        assert_eq!(user_input("5.", "."), "5");
        assert_eq!(user_input("1.5", ","), "1.5");
    }

    #[test]
    fn exact_display_trims_zeros() {
        assert_eq!(display("1500000", 6), "1.5");
        assert_eq!(display("1", 18), "0.000000000000000001");
        assert_eq!(display("42", 0), "42");
        assert_eq!(display("1000000", 6), "1");
        assert_eq!(display("abc", 6), "abc");
    }

    #[test]
    fn rounding_never_overstates_what_is_held() {
        let down = |a: &str, d| rounded(a, d, Rounding::Down, None);
        assert_eq!(down("1234567890000000000000", 18), "1\u{202F}234.56");
        assert_eq!(down("1999999", 6), "1.9999");
        assert_eq!(down("1", 18), "<0.00000001");
        assert_eq!(rounded("1999999", 6, Rounding::Nearest, None), "2");
        assert_eq!(rounded("1000001", 6, Rounding::Up, None), "1.0001");
        assert_eq!(
            rounded("999999999", 6, Rounding::Nearest, None),
            "1\u{202F}000"
        );
        assert_eq!(
            rounded("91865001286110", 18, Rounding::Nearest, None),
            "0.00009187"
        );
        assert_eq!(rounded("32100000000", 9, Rounding::Down, Some(3)), "32.1");
        assert_eq!(rounded("0", 6, Rounding::Down, None), "0");
        assert_eq!(rounded("21000", 0, Rounding::Down, None), "21\u{202F}000");
    }

    #[test]
    fn arithmetic_is_exact_on_digit_strings() {
        assert_eq!(compare("9", "10"), Some(-1));
        assert_eq!(compare("010", "10"), Some(0));
        assert_eq!(compare("x", "1"), None);
        assert_eq!(add("999", "1").unwrap(), "1000");
        assert_eq!(multiply("21000", "32100000000").unwrap(), "674100000000000");
        assert_eq!(multiply("0", "5").unwrap(), "0");
        assert!(add("", "1").is_none());
        assert_eq!(scaled("5", 6, 18), "5000000000000");
        assert_eq!(scaled("0", 6, 18), "0");
    }
}
