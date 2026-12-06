//! Terminal-width aware table rendering used by `--pretty` listings.
//!
//! The default listings print fixed-width columns, which is stable and
//! grep-friendly but pushes wide CJK titles past the right edge of a narrow
//! terminal. `--pretty` swaps in [`tabled`] instead: the table measures the
//! terminal, keeps narrow columns intact, and shortens the widest ones with
//! `...` so every row still fits on one screen line.
//!
//! Column widths are computed here rather than delegated to [`tabled`]'s own
//! truncation. That library cuts on a display-width boundary, which means a
//! full-width CJK character straddling the edge gets replaced by `U+FFFD`.
//! Measuring first and clipping whole characters keeps the output clean.

use tabled::builder::Builder;
use tabled::settings::object::Columns;
use tabled::settings::style::Style;
use tabled::settings::{Alignment, Modify};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Column alignment inside a rendered table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// Width used when the terminal size is unavailable, e.g. piped output.
const FALLBACK_WIDTH: usize = 120;

/// Narrowest table we still render into; below this the columns collapse.
const MIN_WIDTH: usize = 40;

/// Never squeeze a column below this, otherwise everything reads as `a...`.
const MIN_CELL_WIDTH: usize = 6;

/// Columns at or below this width are treated as fixed and never shrunk.
const SHORT_COLUMN: usize = 14;

/// Room reserved for the `...` marker when a cell has to be shortened.
const ELLIPSIS: usize = 3;

/// The terminal width in characters, or a sane default for non-TTY output.
fn terminal_width() -> usize {
    crossterm::terminal::size()
        .map(|(width, _)| usize::from(width))
        .unwrap_or(FALLBACK_WIDTH)
        .max(MIN_WIDTH)
}

/// The display width of `text`, counting CJK characters as two columns.
fn width_of(text: &str) -> usize {
    text.width()
}

/// Shorten `text` to at most `width` display columns, marking the cut with
/// `...`. A character that would overflow is dropped rather than split.
fn clip(text: &str, width: usize) -> String {
    if width_of(text) <= width {
        return text.to_string();
    }
    if width <= ELLIPSIS {
        return cut(text, width);
    }
    let mut clipped = cut(text, width - ELLIPSIS);
    clipped.push_str("...");
    clipped
}

/// Keep the longest prefix of `text` whose display width fits in `width`.
fn cut(text: &str, width: usize) -> String {
    let mut used = 0;
    let mut kept = String::new();
    for character in text.chars() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if used + character_width > width {
            break;
        }
        used += character_width;
        kept.push(character);
    }
    kept
}

/// Squeeze columns until their total fits in `available`.
///
/// Columns already narrower than [`SHORT_COLUMN`] keep their natural width, so
/// ids, dates and counts stay intact. Only the genuinely long columns (`title`,
/// `tags`) share a common ceiling, which keeps them evenly cut instead of
/// sacrificing one column entirely.
fn shrink(widths: &mut [usize], available: usize) {
    if widths.is_empty() {
        return;
    }
    // On a very narrow terminal the comfortable floor no longer fits, so lower
    // it to whatever each column can still get. Never drop to zero, or the
    // table loses its shape entirely.
    let floor = (available / widths.len()).clamp(1, MIN_CELL_WIDTH);

    let fixed: usize = widths.iter().filter(|width| **width <= SHORT_COLUMN).sum();
    let flex: Vec<usize> = widths
        .iter()
        .enumerate()
        .filter(|(_, width)| **width > SHORT_COLUMN)
        .map(|(index, _)| index)
        .collect();
    let budget = available.saturating_sub(fixed);
    if !flex.is_empty() {
        let mut ceiling = flex.iter().map(|index| widths[*index]).max().unwrap_or(0);
        while ceiling > floor {
            let total: usize = flex.iter().map(|index| widths[*index].min(ceiling)).sum();
            if total <= budget {
                break;
            }
            ceiling -= 1;
        }
        for index in &flex {
            widths[*index] = widths[*index].min(ceiling).max(floor);
        }
    }

    // When even the short columns overflow on their own (a very narrow terminal
    // with many columns) there is nothing left to give, so fall back to an
    // across-the-board cap.
    let total: usize = widths.iter().sum();
    if total > available {
        let mut ceiling = *widths.iter().max().unwrap_or(&0);
        while ceiling > floor {
            let total: usize = widths.iter().map(|width| (*width).min(ceiling)).sum();
            if total <= available {
                break;
            }
            ceiling -= 1;
        }
        for width in widths.iter_mut() {
            *width = (*width).min(ceiling).max(floor);
        }
    }
}

/// Render `rows` as a table with `headers` and print it to stdout.
///
/// `aligns` gives one alignment per column; a column without an entry stays
/// left-aligned, which is the natural choice for text fields.
pub fn print(headers: &[&str], rows: &[Vec<String>], aligns: &[Align]) {
    if rows.is_empty() {
        return;
    }

    let columns = headers.len();
    let mut widths = vec![0usize; columns];
    for (index, header) in headers.iter().enumerate() {
        widths[index] = widths[index].max(width_of(header));
    }
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(columns) {
            widths[index] = widths[index].max(width_of(cell));
        }
    }

    let overhead = 3 * columns - 1;
    let available = terminal_width().saturating_sub(overhead);
    if widths.iter().sum::<usize>() > available {
        shrink(&mut widths, available);
    }

    let mut builder = Builder::default();
    let header_cells: Vec<String> = headers
        .iter()
        .enumerate()
        .map(|(index, header)| clip(header, widths[index]))
        .collect();
    builder.push_record(header_cells);
    for row in rows {
        let cells: Vec<String> = (0..columns)
            .map(|index| {
                let cell = row.get(index).map(String::as_str).unwrap_or_default();
                clip(cell, widths[index])
            })
            .collect();
        builder.push_record(cells);
    }

    let mut table = builder.build();
    table.with(Style::psql());
    for (index, align) in aligns.iter().enumerate() {
        let alignment = match align {
            Align::Left => Alignment::left(),
            Align::Right => Alignment::right(),
        };
        table.with(Modify::new(Columns::one(index)).with(alignment));
    }

    println!("{table}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `clip` must measure in display columns, so a 20-column run of CJK
    /// characters is four times as wide as its byte count suggests.
    #[test]
    fn clip_counts_display_width() {
        assert_eq!(width_of("护士"), 4);
        assert_eq!(width_of("nurse"), 5);
    }

    /// A shortened cell keeps its ellipsis inside the budget, never after it.
    #[test]
    fn clip_keeps_the_result_inside_the_budget() {
        assert_eq!(clip("abcdefghij", 6), "abc...");
        assert_eq!(width_of(&clip("abcdefghij", 6)), 6);
    }

    /// Cutting must land on a character boundary instead of producing the
    /// replacement character `tabled` emits when it splits a wide glyph.
    #[test]
    fn clip_never_splits_a_wide_character() {
        let clipped = clip("护士护士护士护士", 7);
        assert_eq!(clipped, "护士...");
        assert!(!clipped.contains('\u{FFFD}'));
        assert!(width_of(&clipped) <= 7);
    }

    /// Text that already fits is returned untouched.
    #[test]
    fn clip_leaves_short_text_alone() {
        assert_eq!(clip("RJ01685011", 10), "RJ01685011");
    }

    /// Narrow columns keep their natural width while wide ones share the cut.
    #[test]
    fn shrink_preserves_short_columns() {
        let mut widths = vec![10, 40, 3, 60];
        shrink(&mut widths, 60);
        assert_eq!(widths[0], 10);
        assert_eq!(widths[2], 3);
        assert_eq!(widths[1], widths[3]);
        assert!(widths.iter().sum::<usize>() <= 60);
    }

    /// An impossible budget still yields usable columns rather than zeros. The
    /// comfortable [`MIN_CELL_WIDTH`] floor is dropped to `available / columns`
    /// so a 12-column budget across three columns leaves four each.
    #[test]
    fn shrink_degrades_gracefully_when_the_budget_is_tiny() {
        let mut widths = vec![30, 30, 30];
        shrink(&mut widths, 12);
        assert_eq!(widths, vec![4, 4, 4]);
        assert!(widths.iter().all(|width| *width > 0));
    }

    /// A table made only of short columns has no flexible column to sacrifice,
    /// so it must still be capped rather than overflowing the terminal.
    #[test]
    fn shrink_caps_a_table_of_only_short_columns() {
        let mut widths = vec![12, 13, 14];
        shrink(&mut widths, 20);
        assert!(widths.iter().sum::<usize>() <= 20);
    }
}
