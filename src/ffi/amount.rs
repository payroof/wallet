//! Exact amount helpers for hosts: everything a UI does with an amount (parse what the user
//! typed, show an amount, compare, add, multiply) is done here, so hosts never do money math.
use super::{WalletError, checked};
use crate::amount::{self, Rounding};

/// Normalises typed text: the device's decimal separator read as `.`, `.5` as `0.5`.
#[uniffi::export]
pub fn amount_user_input(value: String, decimal_separator: String) -> String {
    amount::user_input(&value, &decimal_separator)
}

/// A positive typed amount as atomic units, or an error when it is not exact.
#[uniffi::export]
pub fn amount_parse(value: String, decimals: u8) -> Result<String, WalletError> {
    checked(amount::parse(&value, decimals))
}

/// The exact decimal text of an atomic amount.
#[uniffi::export]
pub fn amount_display(atomic: String, decimals: u8) -> String {
    amount::display(&atomic, decimals)
}

/// The wallet's presentation of an amount. `rounding` is `down`, `up` or `nearest`;
/// `fraction` fixes the decimals shown.
#[uniffi::export]
pub fn amount_rounded(
    atomic: String,
    decimals: u8,
    rounding: String,
    fraction: Option<u8>,
) -> Result<String, WalletError> {
    checked(Rounding::from_name(&rounding).map(|r| amount::rounded(&atomic, decimals, r, fraction)))
}

/// -1, 0 or 1, or nothing when either side is not a digit string.
#[uniffi::export]
pub fn amount_compare(a: String, b: String) -> Option<i32> {
    amount::compare(&a, &b)
}

/// The sum of two digit strings.
#[uniffi::export]
pub fn amount_add(a: String, b: String) -> Option<String> {
    amount::add(&a, &b)
}

/// The product of two digit strings.
#[uniffi::export]
pub fn amount_multiply(a: String, b: String) -> Option<String> {
    amount::multiply(&a, &b)
}

/// The same atomic value with more decimals.
#[uniffi::export]
pub fn amount_scaled(atomic: String, from: u8, to: u8) -> String {
    amount::scaled(&atomic, from, to)
}
