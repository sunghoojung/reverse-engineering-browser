//! A count with the word that agrees with it, for the sentences people read.
use std::fmt::Display;

/// `1 request`, `2 requests`. `one` and `many` hold the words that follow the
/// count and change with it: `("event was", "events were")`.
pub(crate) fn plural<N>(count: N, one: &str, many: &str) -> String
where
    N: Display + PartialEq + From<bool>,
{
    let word = if count == N::from(true) { one } else { many };
    format!("{count} {word}")
}

#[cfg(test)]
mod tests {
    use super::plural;

    #[test]
    fn only_one_is_singular() {
        assert_eq!(plural(0u64, "event was", "events were"), "0 events were");
        assert_eq!(plural(1usize, "event was", "events were"), "1 event was");
        assert_eq!(plural(2u32, "body", "bodies"), "2 bodies");
        assert_eq!(
            plural(u128::from(u64::MAX) + 1, "number", "numbers"),
            "18446744073709551616 numbers"
        );
    }
}
