//! What a field held before and after typing, and whether it took the text.

/// A field's text as the browser reports it: a password field as bullets,
/// so only its length says anything.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Reading {
    pub text: String,
    pub masked: bool,
    /// The value of a number field or of an element with the role
    /// `spinbutton`, whose text can be the page's own spelling of it.
    pub number: Option<f64>,
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// An editable element that is empty can report the line break that keeps it
/// one line tall, and shows a typed space as a no-break space.
fn plain(text: &str) -> String {
    text.replace('\u{a0}', " ")
}

impl Reading {
    pub fn is_empty(&self) -> bool {
        matches!(self.text.as_str(), "" | "\n")
    }
    pub fn characters(&self) -> usize {
        if self.is_empty() {
            0
        } else {
            self.text.chars().count()
        }
    }
    pub fn units(&self) -> usize {
        units(&self.text)
    }

    /// Whether this is what typing `typed` into `before` leaves when
    /// `selected` UTF-16 units of it were selected: the text is there, and
    /// the field grew by exactly that much.
    pub fn took(&self, before: &Reading, selected: usize, typed: &str) -> bool {
        let start = if before.is_empty() { 0 } else { before.units() };
        let expected = start - selected.min(start) + units(typed);
        let after = plain(&self.text);
        let grew = units(&after) == expected
            || after
                .strip_suffix('\n')
                .is_some_and(|line| units(line) == expected);
        grew && (self.masked || after.contains(&plain(typed))) || self.became(before, typed)
    }

    /// Whether the number is now the one typed, and was another before.
    fn became(&self, before: &Reading, typed: &str) -> bool {
        self.number.is_some()
            && self.number != before.number
            && self.number == typed.trim().parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(text: &str) -> Reading {
        Reading {
            text: text.into(),
            ..Reading::default()
        }
    }

    #[test]
    fn a_field_took_the_text_only_when_it_holds_it_and_grew_by_it() {
        let empty = Reading::default();
        assert!(reading("xyz").took(&empty, 0, "xyz"));
        // What the reported bug left: ok, and an empty field.
        assert!(!empty.took(&empty, 0, "xyz"));
        // Added to what was there, or typed over a selection.
        assert!(reading("abcxyz").took(&reading("abc"), 0, "xyz"));
        assert!(reading("xyz").took(&reading("abc"), 3, "xyz"));
        assert!(!reading("abc").took(&reading("abc"), 0, "xyz"));
        // Cut by a length limit, reformatted, or completed by the page.
        assert!(!reading("xy").took(&empty, 0, "xyz"));
        assert!(!reading("(12) 3").took(&empty, 0, "123"));
        assert!(!reading("xyz.example").took(&empty, 0, "xyz"));
        // The same text was there already and nothing was added.
        assert!(!reading("xyz").took(&reading("xyz"), 0, "xyz"));
    }

    #[test]
    fn editable_elements_and_password_fields_are_read_by_what_they_report() {
        let line = reading("\n");
        assert!(line.is_empty());
        assert_eq!(line.characters(), 0);
        assert!(reading("a\u{a0}b\n").took(&line, 0, "a b"));
        let bullets = |count: usize| Reading {
            text: "\u{2022}".repeat(count),
            masked: true,
            number: None,
        };
        assert!(bullets(4).took(&bullets(0), 0, "pass"));
        assert!(!bullets(3).took(&bullets(0), 0, "pass"));
        // A number field reads as the text in it, and an element that only acts
        // as one by its number.
        assert!(reading("12.50").took(&reading("12"), 0, ".50"));
        let number = |number| Reading {
            number,
            ..Reading::default()
        };
        assert!(number(Some(42.0)).took(&number(Some(7.0)), 0, "42"));
        assert!(!number(Some(42.0)).took(&number(Some(42.0)), 0, "42"));
        assert!(!number(Some(100.0)).took(&number(None), 0, "420"));
        assert!(!number(None).took(&number(None), 0, "x"));
        assert_eq!(reading("🙂a").characters(), 2);
        assert!(reading("🙂a").took(&reading("a"), 0, "🙂"));
    }
}
