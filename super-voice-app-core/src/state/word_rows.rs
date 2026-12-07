// SPDX-License-Identifier: GPL-3.0-only
//! A list edited one field per item: a context's words to listen for, a voice
//! command's phrases. Each row keeps an id for its life, so the row Enter
//! makes can be focused, and the last row is an empty one the next item is
//! typed into.

use std::sync::atomic::{AtomicU64, Ordering};

/// The rows: each item with its id, in order.
pub type Rows = Vec<(RowId, String)>;

/// Rows for `items`, plus the trailing empty row the next item goes in.
///
/// The trailing row costs nothing, because blanks are dropped on save. It is
/// what makes "add an item" a thing you type into rather than a button you
/// have to find first.
#[must_use]
pub fn rows(items: &[String]) -> Rows {
    items
        .iter()
        .map(|item| (RowId::unique(), item.clone()))
        .chain(std::iter::once((RowId::unique(), String::new())))
        .collect()
}

/// Insert an empty row after `index` and return its id, so the caller can
/// focus it.
pub fn insert_row_after(rows: &mut Rows, index: usize) -> RowId {
    let id = RowId::unique();
    let at = (index + 1).min(rows.len());
    rows.insert(at, (id, String::new()));
    id
}

/// Remove row `index`, returning the id of the row to focus instead.
///
/// Never removes the last remaining row: a list with no rows at all has
/// nowhere to type the next item, and the user would have to close and
/// reopen it to get one back.
pub fn remove_row(rows: &mut Rows, index: usize) -> Option<RowId> {
    if rows.len() <= 1 || index >= rows.len() {
        return None;
    }
    rows.remove(index);
    let focus = index.saturating_sub(1);
    rows.get(focus).map(|(id, _)| *id)
}

/// Replace row `index` with `value`, splitting a pasted multi-line blob
/// across rows.
///
/// The split is the one real advantage a textarea had, kept: pasting a list
/// someone had in a document should land as a list, not as one item with
/// newlines in it.
pub fn set_row(rows: &mut Rows, index: usize, value: &str) {
    if index >= rows.len() {
        return;
    }
    let mut lines = value.split(['\n', '\r']).filter(|l| !l.trim().is_empty());
    let Some(first) = lines.next() else {
        // Cleared, or pasted whitespace: the row is now empty, which is
        // allowed — it is the trailing row's normal state.
        rows[index].1 = value.trim().to_string();
        return;
    };
    rows[index].1 = first.to_string();
    let rest: Vec<_> = lines
        .map(|line| (RowId::unique(), line.trim().to_string()))
        .collect();
    if !rest.is_empty() {
        let at = index + 1;
        rows.splice(at..at, rest);
    }
}

/// The items the rows hold, trimmed, without the blank rows.
#[must_use]
pub fn items(rows: &Rows) -> Vec<String> {
    rows.iter()
        .map(|(_, item)| item.trim())
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

/// A row's id, kept for the row's life so the row a key press made can be
/// focused. Each app turns it into its toolkit's own widget id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RowId(u64);

impl RowId {
    /// An id no other row has had.
    pub(crate) fn unique() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The number behind the id, for building a toolkit's id from it.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(rows: &Rows) -> Vec<&str> {
        rows.iter().map(|(_, item)| item.as_str()).collect()
    }

    #[test]
    fn a_list_ends_with_an_empty_row() {
        let rows = rows(&["hang on".to_string()]);
        assert_eq!(values(&rows), ["hang on", ""]);
        assert_eq!(items(&rows), ["hang on"]);
    }

    #[test]
    fn enter_opens_a_row_after_and_remove_keeps_one() {
        let mut rows = rows(&["a".to_string()]);
        let id = insert_row_after(&mut rows, 0);
        assert_eq!(rows[1].0, id);
        assert_eq!(values(&rows), ["a", "", ""]);
        assert_eq!(remove_row(&mut rows, 1), Some(rows[0].0));
        remove_row(&mut rows, 0);
        assert_eq!(remove_row(&mut rows, 0), None, "the last row stays");
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn a_pasted_list_lands_one_item_a_row() {
        let mut rows = rows(&[]);
        set_row(&mut rows, 0, "hang on\n wait \n\nhold on");
        assert_eq!(values(&rows), ["hang on", "wait", "hold on"]);
        set_row(&mut rows, 1, "   ");
        assert_eq!(items(&rows), ["hang on", "hold on"]);
    }
}
