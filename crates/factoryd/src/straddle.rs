//! Tests: a secret's value across the place a text is cut.

use factory_agent::{Redactor, SecretVariable};

/// The value, whose first two characters ("QZ") appear in nothing the
/// tests write around it.
pub(crate) const VALUE: &str = "QZJ7wvq3KpL9mRt2YbNH";

pub(crate) fn redactor() -> Redactor {
    Redactor::new(&[SecretVariable {
        secret: "AWS".into(),
        variable: "AWS_SECRET".into(),
        value: zeroize::Zeroizing::new(VALUE.into()),
        file: false,
        public: false,
        binary: false,
    }])
}

/// Checks that `shown` shows no piece of the value in a text it cuts after
/// `cut` characters, with the value starting a few characters before the
/// cut.
pub(crate) fn no_piece_across(cut: usize, shown: impl Fn(&Redactor, &str) -> String) {
    let redactor = redactor();
    for before in [2, 10, 18] {
        let text = format!("{}{VALUE}{}", "x".repeat(cut - before), "y".repeat(50));
        let said = shown(&redactor, &text);
        assert!(!said.contains('y'), "{before}: not cut, so this proves nothing: {said}");
        assert!(!said.contains(&VALUE[..2]), "{before}: a piece of the value shows: {said}");
    }
}

/// As `no_piece_across`, for a text cut to its last `cut` characters.
pub(crate) fn no_piece_across_end(cut: usize, shown: impl Fn(&Redactor, &str) -> String) {
    let redactor = redactor();
    for after in [2, 10, 18] {
        let text = format!("{}{VALUE}{}", "y".repeat(50), "x".repeat(cut - after));
        let said = shown(&redactor, &text);
        assert!(!said.contains('y'), "{after}: not cut, so this proves nothing: {said}");
        assert!(!said.contains(&VALUE[VALUE.len() - 2..]), "{after}: a piece of the value shows: {said}");
    }
}
