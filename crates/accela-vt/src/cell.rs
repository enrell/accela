//! Cells, attributes and rows. Memory layout matters: a [`Cell`] is 16 bytes and
//! scrollback rows are trimmed of trailing blanks.

/// A cell color. 4 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Bit flags stored in [`Attrs::flags`].
pub mod flags {
    pub const BOLD: u16 = 1 << 0;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const INVERSE: u16 = 1 << 3;
    pub const HIDDEN: u16 = 1 << 4;
    pub const STRIKE: u16 = 1 << 5;
    pub const BLINK: u16 = 1 << 6;
    pub const OVERLINE: u16 = 1 << 7;
    /// First half of a double-width character.
    pub const WIDE: u16 = 1 << 8;
    /// Second half of a double-width character; renders nothing.
    pub const WIDE_SPACER: u16 = 1 << 9;
    /// Underline style lives in bits 10..13 (see [`super::Underline`]).
    pub const UNDERLINE_SHIFT: u16 = 10;
    pub const UNDERLINE_MASK: u16 = 0b111 << UNDERLINE_SHIFT;
    /// The cell has zero-width characters attached (see [`super::Row::combining`]).
    pub const COMBINING: u16 = 1 << 13;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Underline {
    None = 0,
    Single = 1,
    Double = 2,
    Curly = 3,
    Dotted = 4,
    Dashed = 5,
}

/// Visual attributes. 12 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct Attrs {
    pub fg: Color,
    pub bg: Color,
    pub flags: u16,
    /// Index into the terminal's extra-attribute table (hyperlink, underline color). 0 = none.
    pub ext: u16,
}

impl Attrs {
    pub fn has(&self, f: u16) -> bool {
        self.flags & f != 0
    }

    pub fn underline(&self) -> Underline {
        match (self.flags & flags::UNDERLINE_MASK) >> flags::UNDERLINE_SHIFT {
            1 => Underline::Single,
            2 => Underline::Double,
            3 => Underline::Curly,
            4 => Underline::Dotted,
            5 => Underline::Dashed,
            _ => Underline::None,
        }
    }

    pub fn set_underline(&mut self, u: Underline) {
        self.flags = (self.flags & !flags::UNDERLINE_MASK) | ((u as u16) << flags::UNDERLINE_SHIFT);
    }

    /// Attributes that survive into erased cells (background color erase).
    pub fn erased(&self) -> Attrs {
        Attrs { bg: self.bg, ..Attrs::default() }
    }
}

/// One grid cell. 16 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub c: char,
    pub attrs: Attrs,
}

impl Default for Cell {
    fn default() -> Self {
        Self { c: ' ', attrs: Attrs::default() }
    }
}

impl Cell {
    pub fn blank(attrs: Attrs) -> Self {
        Self { c: ' ', attrs }
    }

    pub fn is_default_blank(&self) -> bool {
        self.c == ' ' && self.attrs == Attrs::default()
    }
}

/// A line of cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The line continues on the next row (soft wrap). Used for reflow and selection.
    pub wrapped: bool,
    /// Zero-width characters (combining marks, ZWJ sequences, variation selectors)
    /// attached to a column. Sparse: almost always empty.
    pub combining: Vec<(u16, Box<str>)>,
    /// Shell-integration marks (OSC 133) on this line. Boxed because almost no line has any.
    marks: Option<Box<Marks>>,
    /// High-water mark: every cell at index `>= dirty` is `Cell::default()`. An upper
    /// bound kept by every mutator, so resetting or trimming a row touches only what was
    /// written (a 7-char line in a 200-column terminal costs 7 cells, not 200).
    dirty: u16,
}

/// What a shell-integration mark says about the spot it sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// OSC 133;A.
    PromptStart,
    /// OSC 133;B: what the user types starts here.
    InputStart,
    /// OSC 133;C.
    OutputStart,
    /// OSC 133;D (exclusive).
    OutputEnd,
}

/// A shell-integration mark. A line can hold several: the end of one command's output,
/// the next prompt and the start of its input usually share one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub kind: MarkKind,
    /// May be one past the last column (the text before the mark filled the line).
    pub col: u16,
    /// The command block it belongs to (see [`crate::blocks::CommandBlock::id`]); 0 for a
    /// prompt that was abandoned (Ctrl+C, empty Enter).
    pub block: u32,
}

/// Marks of one line, oldest first.
type Marks = Vec<Mark>;

impl Row {
    pub fn new(cols: usize, blank: Cell) -> Self {
        let dirty = if blank.is_default_blank() { 0 } else { cols as u16 };
        Self { cells: vec![blank; cols], wrapped: false, combining: Vec::new(), marks: None, dirty }
    }

    /// A copy for the scrollback: trailing blanks are not stored, and the zero-width
    /// characters and marks are moved out of `self` rather than cloned.
    pub(crate) fn take_history(&mut self) -> Self {
        // The blanks at the end of a wrapped line are text: the words on either side of the
        // wrap would run together without them.
        let len = if self.wrapped { self.cells.len() } else { self.trimmed_len() };
        Self {
            cells: self.cells[..len].to_vec(),
            wrapped: self.wrapped,
            combining: std::mem::take(&mut self.combining),
            marks: self.marks.take(),
            dirty: len as u16,
        }
    }

    pub fn marks(&self) -> &[Mark] {
        self.marks.as_deref().map_or(&[], |m| m)
    }

    /// Whether a shell prompt starts on this line.
    pub fn is_prompt_start(&self) -> bool {
        self.marks().iter().any(|m| m.kind == MarkKind::PromptStart)
    }

    /// Add a mark, replacing the one of the same kind and block. Bounded: a program that
    /// keeps printing marks without moving only keeps its last few.
    pub(crate) fn set_mark(&mut self, mark: Mark) {
        const MAX_PER_ROW: usize = 16;
        self.clear_mark(mark.kind, mark.block);
        let marks = self.marks.get_or_insert_default();
        if marks.len() >= MAX_PER_ROW {
            marks.remove(0);
        }
        marks.push(mark);
    }

    pub(crate) fn clear_mark(&mut self, kind: MarkKind, block: u32) {
        self.retain_marks(|m| m.kind != kind || m.block != block);
    }

    pub(crate) fn retain_marks(&mut self, keep: impl FnMut(&Mark) -> bool) {
        if let Some(marks) = &mut self.marks {
            marks.retain(keep);
            if marks.is_empty() {
                self.marks = None;
            }
        }
    }

    pub(crate) fn clear_marks(&mut self) {
        self.marks = None;
    }

    #[inline]
    pub(crate) fn touch(&mut self, end: usize) {
        let end = end.min(self.cells.len()) as u16;
        if end > self.dirty {
            self.dirty = end;
        }
    }

    /// Mark the whole row as possibly non-blank (after direct writes to `cells`).
    pub fn mark_dirty(&mut self) {
        self.dirty = self.cells.len() as u16;
    }

    /// See the `dirty` field: cells from here on are all default blanks.
    pub fn dirty_end(&self) -> usize {
        (self.dirty as usize).min(self.cells.len())
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Reset to blanks, reusing the allocation.
    pub fn reset(&mut self, cols: usize, blank: Cell) {
        if blank.is_default_blank() && self.cells.len() == cols {
            // Only the written prefix needs clearing.
            let d = self.dirty_end();
            self.cells[..d].fill(blank);
            self.dirty = 0;
        } else {
            self.cells.clear();
            self.cells.resize(cols, blank);
            self.dirty = if blank.is_default_blank() { 0 } else { cols as u16 };
        }
        self.wrapped = false;
        self.combining.clear();
        self.marks = None;
    }

    pub fn combining_at(&self, col: usize) -> Option<&str> {
        self.combining.iter().find(|(c, _)| *c as usize == col).map(|(_, s)| &**s)
    }

    pub fn push_combining(&mut self, col: usize, ch: char) {
        const MAX_PER_CELL: usize = 32;
        if col >= self.cells.len() {
            return;
        }
        self.cells[col].attrs.flags |= flags::COMBINING;
        self.touch(col + 1);
        if let Some((_, s)) = self.combining.iter_mut().find(|(c, _)| *c as usize == col) {
            if s.chars().count() < MAX_PER_CELL {
                let mut st = String::from(&**s);
                st.push(ch);
                *s = st.into_boxed_str();
            }
        } else {
            self.combining.push((col as u16, ch.to_string().into_boxed_str()));
        }
    }

    pub(crate) fn drop_combining(&mut self, from: usize, to: usize) {
        if !self.combining.is_empty() {
            self.combining.retain(|(c, _)| !((from..to).contains(&(*c as usize))));
        }
    }

    /// Write a cell, dropping zero-width chars previously attached to it.
    #[inline]
    pub fn set(&mut self, col: usize, cell: Cell) {
        if self.cells[col].attrs.flags & flags::COMBINING != 0 {
            self.drop_combining(col, col + 1);
        }
        self.cells[col] = cell;
        if !cell.is_default_blank() {
            self.touch(col + 1);
        }
    }

    /// Fill `from..to` with `blank`, keeping wide characters consistent at the edges.
    pub fn erase(&mut self, from: usize, to: usize, blank: Cell) {
        let len = self.cells.len();
        let to = to.min(len);
        if from >= to {
            return;
        }
        let from = if self.is_paired_spacer(from) { from - 1 } else { from };
        let to = if self.cells[to - 1].attrs.has(flags::WIDE) && to < len { to + 1 } else { to };
        self.drop_combining(from, to);
        self.cells[from..to].fill(blank);
        if !blank.is_default_blank() {
            self.touch(to);
        }
    }

    /// Insert `n` blanks at `col`, shifting the rest right (cells pushed past the end are lost).
    pub fn insert_blanks(&mut self, col: usize, n: usize, blank: Cell) {
        let len = self.cells.len();
        if col >= len {
            return;
        }
        let n = n.min(len - col);
        self.split_wide_at(col, blank);
        self.cells[col..].rotate_right(n);
        self.cells[col..col + n].fill(blank);
        // A wide char cut in half at the right edge.
        if self.cells[len - 1].attrs.has(flags::WIDE) {
            self.cells[len - 1] = blank;
        }
        if !self.combining.is_empty() {
            self.combining.retain_mut(|(c, _)| {
                if (*c as usize) >= col {
                    *c += n as u16;
                }
                (*c as usize) < len
            });
        }
        // Content moved right by up to `n`.
        self.touch(self.dirty as usize + n);
        if !blank.is_default_blank() {
            self.touch(col + n);
        }
    }

    /// Delete `n` cells at `col`, shifting the rest left and filling the end with blanks.
    pub fn delete_cells(&mut self, col: usize, n: usize, blank: Cell) {
        let len = self.cells.len();
        if col >= len {
            return;
        }
        let n = n.min(len - col);
        self.split_wide_at(col, blank);
        self.split_wide_at(col + n, blank);
        // Wrap padding at the end would otherwise slide into the middle of the line.
        if self.cells[len - 1].attrs.has(flags::WIDE_SPACER) && !self.is_paired_spacer(len - 1) {
            self.cells[len - 1] = blank;
        }
        self.drop_combining(col, col + n);
        self.cells[col..].rotate_left(n);
        self.cells[len - n..].fill(blank);
        for (c, _) in &mut self.combining {
            if (*c as usize) >= col + n {
                *c -= n as u16;
            }
        }
        if !blank.is_default_blank() {
            self.mark_dirty();
        }
    }

    /// Whether `col` is the second half of a wide char (as opposed to wrap padding).
    #[inline]
    pub fn is_paired_spacer(&self, col: usize) -> bool {
        col > 0
            && col < self.cells.len()
            && self.cells[col].attrs.has(flags::WIDE_SPACER)
            && self.cells[col - 1].attrs.has(flags::WIDE)
    }

    /// If `col` is the spacer half of a wide char, blank both halves.
    fn split_wide_at(&mut self, col: usize, blank: Cell) {
        if self.is_paired_spacer(col) {
            self.cells[col - 1] = blank;
            self.cells[col] = blank;
            if !blank.is_default_blank() {
                self.touch(col + 1);
            }
        }
    }

    /// Insert `n` blanks at `col`, shifting cells up to `end` (exclusive) right; cells
    /// pushed past `end` are lost. Used inside left/right margins.
    pub fn insert_blanks_in(&mut self, col: usize, n: usize, end: usize, blank: Cell) {
        let end = end.min(self.cells.len());
        if col >= end {
            return;
        }
        let n = n.min(end - col);
        self.drop_combining(end - n, end);
        self.cells[col..end].rotate_right(n);
        self.cells[col..col + n].fill(blank);
        self.shift_combining(col, end, n as isize);
        self.repair_wide(blank);
    }

    /// Delete `n` cells at `col`, shifting cells up to `end` (exclusive) left and
    /// filling the gap before `end` with blanks.
    pub fn delete_cells_in(&mut self, col: usize, n: usize, end: usize, blank: Cell) {
        let end = end.min(self.cells.len());
        if col >= end {
            return;
        }
        let n = n.min(end - col);
        self.drop_combining(col, col + n);
        self.cells[col..end].rotate_left(n);
        self.cells[end - n..end].fill(blank);
        self.shift_combining(col + n, end, -(n as isize));
        self.repair_wide(blank);
    }

    fn shift_combining(&mut self, from: usize, to: usize, by: isize) {
        for (c, _) in &mut self.combining {
            if (from..to).contains(&(*c as usize)) {
                *c = (*c as isize + by) as u16;
            }
        }
    }

    /// Copy cells `from..to` (and their zero-width chars) from `src`.
    pub fn copy_range_from(&mut self, src: &Row, from: usize, to: usize, blank: Cell) {
        let to = to.min(self.cells.len()).min(src.cells.len());
        if from >= to {
            return;
        }
        self.drop_combining(from, to);
        self.cells[from..to].copy_from_slice(&src.cells[from..to]);
        for (c, z) in &src.combining {
            if (from..to).contains(&(*c as usize)) {
                self.combining.push((*c, z.clone()));
            }
        }
        self.repair_wide(blank);
    }

    /// Blank any half of a wide char whose other half was cut off (after a partial-row
    /// move inside margins). Wrap padding in the last column is kept.
    pub fn repair_wide(&mut self, blank: Cell) {
        // Callers rearranged cells arbitrarily: be conservative about the high-water mark.
        self.mark_dirty();
        let len = self.cells.len();
        for c in 0..len {
            let a = self.cells[c].attrs;
            let orphan_wide = a.has(flags::WIDE) && !(c + 1 < len && self.cells[c + 1].attrs.has(flags::WIDE_SPACER));
            let orphan_spacer =
                a.has(flags::WIDE_SPACER) && !(c > 0 && self.cells[c - 1].attrs.has(flags::WIDE)) && c + 1 != len;
            if orphan_wide || orphan_spacer {
                self.cells[c] = blank;
            }
        }
    }

    /// Length without trailing default blanks.
    pub fn trimmed_len(&self) -> usize {
        let d = self.dirty_end();
        self.cells[..d].iter().rposition(|c| !c.is_default_blank()).map_or(0, |i| i + 1)
    }

    /// Resize to `cols`, padding with default blanks.
    pub fn resize(&mut self, cols: usize) {
        let len = self.cells.len();
        // Wrap padding only makes sense in the last column.
        if cols != len
            && len > 0
            && self.cells[len - 1].attrs.has(flags::WIDE_SPACER)
            && !self.is_paired_spacer(len - 1)
        {
            self.cells[len - 1] = Cell::default();
        }
        if cols < self.cells.len() {
            if cols > 0 && self.cells[cols - 1].attrs.has(flags::WIDE) {
                self.cells[cols - 1] = Cell::default();
            }
            self.drop_combining(cols, usize::MAX);
        }
        self.cells.resize(cols, Cell::default());
        self.dirty = self.dirty.min(cols as u16);
    }

    /// Shrink storage for scrollback: drop trailing default blanks (except those of a
    /// wrapped line, see [`Row::take_history`]).
    pub fn compact(&mut self) {
        let n = if self.wrapped { self.cells.len() } else { self.trimmed_len() };
        self.cells.truncate(n);
        self.dirty = n as u16;
        if self.cells.capacity() > n + 16 {
            self.cells.shrink_to_fit();
        }
    }

    /// Text of columns `from..to` (spacers skipped, zero-width chars included).
    pub fn text(&self, from: usize, to: usize, out: &mut String) {
        let to = to.min(self.cells.len());
        for col in from..to {
            let cell = &self.cells[col];
            if cell.attrs.has(flags::WIDE_SPACER) {
                continue;
            }
            if cell.c == crate::graphics::PLACEHOLDER {
                // Part of a picture, not text.
                out.push(' ');
                continue;
            }
            out.push(cell.c);
            if cell.attrs.has(flags::COMBINING)
                && let Some(s) = self.combining_at(col)
            {
                out.push_str(s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_stay_small() {
        assert_eq!(std::mem::size_of::<Color>(), 4);
        assert_eq!(std::mem::size_of::<Attrs>(), 12);
        assert_eq!(std::mem::size_of::<Cell>(), 16);
    }

    #[test]
    fn underline_bits_roundtrip() {
        let mut a = Attrs::default();
        for u in [
            Underline::Single,
            Underline::Double,
            Underline::Curly,
            Underline::Dotted,
            Underline::Dashed,
            Underline::None,
        ] {
            a.set_underline(u);
            assert_eq!(a.underline(), u);
        }
        a.flags |= flags::BOLD;
        a.set_underline(Underline::Curly);
        assert!(a.has(flags::BOLD));
    }

    fn row(s: &str) -> Row {
        let mut r = Row::new(s.chars().count(), Cell::default());
        for (i, c) in s.chars().enumerate() {
            r.cells[i].c = c;
        }
        // Direct writes to `cells` must declare themselves.
        r.mark_dirty();
        r
    }

    fn text(r: &Row) -> String {
        let mut s = String::new();
        r.text(0, r.len(), &mut s);
        s
    }

    #[test]
    fn insert_and_delete() {
        let mut r = row("abcdef");
        r.insert_blanks(1, 2, Cell::default());
        assert_eq!(text(&r), "a  bcd");
        r.delete_cells(1, 2, Cell::default());
        assert_eq!(text(&r), "abcd  ");
    }

    #[test]
    fn erase_splits_wide_pairs() {
        let mut r = row("ab  ");
        r.cells[1].attrs.flags |= flags::WIDE;
        r.cells[2].attrs.flags |= flags::WIDE_SPACER;
        r.erase(2, 3, Cell::default());
        assert_eq!(r.cells[1], Cell::default());
        assert_eq!(r.cells[2], Cell::default());
    }

    #[test]
    fn combining_follows_shifts() {
        let mut r = row("abc ");
        r.push_combining(1, '\u{301}');
        r.insert_blanks(0, 1, Cell::default());
        assert_eq!(r.combining_at(2), Some("\u{301}"));
        r.delete_cells(0, 1, Cell::default());
        assert_eq!(r.combining_at(1), Some("\u{301}"));
        assert_eq!(text(&r), "ab\u{301}c ");
        r.set(1, Cell::default());
        assert_eq!(r.combining_at(1), None);
    }

    #[test]
    fn bounded_insert_and_delete() {
        let mut r = row("abcdefgh");
        r.insert_blanks_in(2, 2, 6, Cell::default());
        assert_eq!(text(&r), "ab  cdgh");
        r.delete_cells_in(1, 3, 6, Cell::default());
        assert_eq!(text(&r), "acd   gh");
    }

    #[test]
    fn bounded_ops_repair_cut_wide_chars() {
        let mut r = row("ab    ");
        r.cells[2] = Cell { c: '日', attrs: Attrs { flags: flags::WIDE, ..Attrs::default() } };
        r.cells[3].attrs.flags = flags::WIDE_SPACER;
        // Margin end at 3 cuts the wide char's spacer off: the leftover half is blanked.
        r.insert_blanks_in(0, 1, 3, Cell::default());
        assert!(r.cells.iter().all(|c| !c.attrs.has(flags::WIDE) && !(c.attrs.has(flags::WIDE_SPACER))));
    }

    #[test]
    fn copy_range_with_combining() {
        let mut src = row("xyz");
        src.push_combining(1, '\u{301}');
        let mut dst = row("abc");
        dst.copy_range_from(&src, 1, 3, Cell::default());
        assert_eq!(text(&dst), "ay\u{301}z");
    }

    #[test]
    fn reset_clears_only_the_written_prefix() {
        let mut r = Row::new(200, Cell::default());
        assert_eq!(r.dirty_end(), 0);
        r.set(3, Cell { c: 'x', attrs: Attrs::default() });
        assert_eq!(r.dirty_end(), 4);
        r.insert_blanks(0, 2, Cell::default());
        assert_eq!(r.dirty_end(), 6);
        assert_eq!(r.trimmed_len(), 6);
        r.reset(200, Cell::default());
        assert!(r.cells.iter().all(|c| *c == Cell::default()));
        assert_eq!(r.dirty_end(), 0);
        // A colored blank (BCE) makes the whole row dirty.
        let bce = Cell::blank(Attrs { bg: Color::Indexed(4), ..Attrs::default() });
        r.erase(10, 20, bce);
        assert_eq!(r.dirty_end(), 20);
        r.reset(200, bce);
        assert_eq!(r.dirty_end(), 200);
    }

    #[test]
    fn compact_trims_trailing_blanks() {
        let mut r = row("ab   ");
        r.compact();
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn wrapped_rows_keep_their_trailing_blanks() {
        let mut r = row("ab   ");
        r.wrapped = true;
        assert_eq!(r.take_history().len(), 5);
        r.compact();
        assert_eq!(r.len(), 5);
    }

    #[test]
    fn marks_are_replaced_and_bounded() {
        let mut r = row("ab");
        let m = |kind, col, block| Mark { kind, col, block };
        assert!(r.marks().is_empty() && !r.is_prompt_start());
        r.set_mark(m(MarkKind::PromptStart, 0, 1));
        r.set_mark(m(MarkKind::InputStart, 2, 1));
        r.set_mark(m(MarkKind::InputStart, 1, 1));
        assert_eq!(r.marks(), [m(MarkKind::PromptStart, 0, 1), m(MarkKind::InputStart, 1, 1)]);
        assert!(r.is_prompt_start());
        r.clear_mark(MarkKind::PromptStart, 1);
        r.clear_mark(MarkKind::InputStart, 1);
        assert!(r.marks.is_none());
        for i in 0..1000 {
            r.set_mark(m(MarkKind::OutputEnd, 0, i));
        }
        assert_eq!(r.marks().len(), 16);
        assert_eq!(r.marks()[15].block, 999);
        r.reset(2, Cell::default());
        assert!(r.marks().is_empty());
    }
}
