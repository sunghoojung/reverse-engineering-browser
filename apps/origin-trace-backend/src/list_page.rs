//! One page of an answer that is whole by default: `offset` and `limit` count
//! rows, and an answer of several lists applies them to each, so one offset
//! walks them all. The page says every list's total and the next offset.
use serde_json::{Map, Value, json};
use std::ops::Range;

/// Rows of a page when a request gives only an offset.
pub(crate) const DEFAULT_ROWS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ListPage {
    pub offset: usize,
    pub limit: usize,
}

impl ListPage {
    /// The positions of this page in a list of `total` rows.
    pub(crate) fn range(&self, total: usize) -> Range<usize> {
        let start = self.offset.min(total);
        start..self.offset.saturating_add(self.limit).min(total)
    }

    /// Whether the row at `position` is on this page.
    pub(crate) fn holds(&self, position: usize) -> bool {
        position
            .checked_sub(self.offset)
            .is_some_and(|row| row < self.limit)
    }

    /// The `page` member: what was asked, each list's total, and the offset
    /// that continues the longest one, or null at the end of all of them.
    pub(crate) fn describe(&self, totals: &[(&str, usize)]) -> Value {
        self.describe_to(self.offset.saturating_add(self.limit), totals)
    }

    /// [`describe`](Self::describe) of a page that ended before offset `next`,
    /// as a page that also stops at a size can.
    pub(crate) fn describe_to(&self, next: usize, totals: &[(&str, usize)]) -> Value {
        json!({
            "offset": self.offset,
            "limit": self.limit,
            "totals": totals.iter().map(|(name, total)| ((*name).to_owned(), json!(total)))
                .collect::<Map<_, _>>(),
            "next_offset": totals.iter().any(|(_, total)| *total > next).then_some(next),
        })
    }

    /// Keeps this page of each of `lists` in `document` and adds its `page`.
    pub(crate) fn cut(&self, document: &mut Value, lists: &[&str]) {
        let totals = lists
            .iter()
            .filter_map(|name| {
                let rows = document.get_mut(*name)?.as_array_mut()?;
                let total = rows.len();
                let range = self.range(total);
                rows.truncate(range.end);
                rows.drain(..range.start);
                Some((*name, total))
            })
            .collect::<Vec<_>>();
        document["page"] = self.describe(&totals);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_of_several_lists_walk_each_to_its_last_row() {
        let whole = json!({"a": (0..7).collect::<Vec<_>>(), "b": ["x"], "c": [], "kept": 1});
        let mut offset = Some(0);
        let mut seen = Map::new();
        let mut pages = 0;
        while let Some(at) = offset {
            let page = ListPage {
                offset: at,
                limit: 3,
            };
            let mut document = whole.clone();
            page.cut(&mut document, &["a", "b", "c"]);
            assert_eq!(document["kept"], 1);
            assert_eq!(document["page"]["totals"], json!({"a": 7, "b": 1, "c": 0}));
            for name in ["a", "b", "c"] {
                let rows = document[name].as_array().unwrap().clone();
                seen.entry(name)
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .unwrap()
                    .extend(rows);
            }
            offset = document["page"]["next_offset"]
                .as_u64()
                .map(|next| next as usize);
            pages += 1;
        }
        assert_eq!(pages, 3);
        assert_eq!(seen["a"], whole["a"]);
        assert_eq!(seen["b"], whole["b"]);
        assert_eq!(seen["c"], whole["c"]);
        let past = ListPage {
            offset: 9,
            limit: usize::MAX,
        };
        assert!(past.range(7).is_empty());
        assert!(!past.holds(8) && past.holds(9));
        assert_eq!(past.describe(&[("a", 7)])["next_offset"], Value::Null);
    }
}
