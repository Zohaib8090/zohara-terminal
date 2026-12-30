//! Finding text in a pane's output and history.
//!
//! `ut-search` works on strings; this maps what it finds back onto lines
//! and columns of the terminal, where wide characters take two columns.

use ut_grid::Terminal;
use ut_search::{search, SearchOptions};

/// One hit: the absolute line and its first and last column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub line: u64,
    pub from: usize,
    pub to: usize,
}

/// The open search in a pane.
#[derive(Debug, Clone, Default)]
pub struct Find {
    pub query: String,
    pub options: SearchOptions,
    pub hits: Vec<Hit>,
    pub current: usize,
    /// Why the pattern can't be searched for (a broken regular expression).
    pub error: Option<String>,
}

/// The column each byte of a line's text is in.
fn columns(terminal: &Terminal, line: u64) -> Vec<usize> {
    let mut out = Vec::new();
    if let Some((cells, _)) = terminal.grid().line(line) {
        for (col, cell) in cells.iter().enumerate().filter(|(_, c)| c.width != 0) {
            out.extend(std::iter::repeat_n(col, cell.text.len()));
        }
        out.push(cells.len());
    }
    out
}

impl Find {
    /// Search again; stays on the hit nearest the one that was current.
    pub fn run(&mut self, terminal: &Terminal) {
        let near = self.hits.get(self.current).map(|h| (h.line, h.from));
        self.hits.clear();
        self.error = None;
        let lines = terminal.lines();
        let text: Vec<String> = lines.iter().map(|(_, t)| t.clone()).collect();
        match search(&text, &self.query, &self.options) {
            Ok(found) => {
                for m in found.iter().filter(|m| m.end > m.start) {
                    let line = lines[m.line].0;
                    let cols = columns(terminal, line);
                    let from = cols.get(m.start).copied().unwrap_or(0);
                    let to = cols.get(m.end - 1).copied().unwrap_or(from);
                    self.hits.push(Hit { line, from, to });
                }
            }
            Err(ut_search::SearchError::InvalidPattern(why)) => {
                self.error = Some(why.lines().last().unwrap_or("not a valid pattern").trim_start_matches("error: ").to_string());
            }
        }
        // A new search starts at the newest hit, where the eye already is.
        self.current = match near {
            Some(at) => self.hits.iter().position(|h| (h.line, h.from) >= at).unwrap_or(self.hits.len().saturating_sub(1)),
            None => self.hits.len().saturating_sub(1),
        };
    }

    pub fn step(&mut self, forward: bool) {
        let n = self.hits.len();
        if n > 0 {
            self.current = if forward { (self.current + 1) % n } else { (self.current + n - 1) % n };
        }
    }

    /// Is `(line, col)` in a hit, and is that the current one?
    pub fn at(&self, line: u64, col: usize) -> Option<bool> {
        // Hits are in line order, so only those on this line are looked at.
        let start = self.hits.partition_point(|h| h.line < line);
        self.hits[start..].iter().enumerate().take_while(|(_, h)| h.line == line).find(|(_, h)| h.from <= col && col <= h.to).map(|(i, _)| start + i == self.current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ut_search::Mode;

    fn terminal() -> Terminal {
        let mut t = Terminal::new(20, 3);
        t.feed("one Error\r\n中文 error\r\ntwo\r\nerror three\r\nend".as_bytes());
        t
    }

    #[test]
    fn hits_are_in_columns_and_wrap_around() {
        let t = terminal();
        let mut f = Find { query: "error".into(), ..Default::default() };
        f.run(&t);
        assert_eq!(f.hits.len(), 3);
        assert_eq!((f.hits[1].from, f.hits[1].to), (5, 9), "wide characters take two columns");
        assert_eq!(f.current, 2, "starts at the newest");
        f.step(true);
        assert_eq!(f.current, 0);
        assert_eq!(f.at(f.hits[0].line, 4), Some(true));
        assert_eq!(f.at(f.hits[1].line, 5), Some(false));
        assert_eq!(f.at(f.hits[1].line, 0), None);
    }

    #[test]
    fn a_broken_pattern_is_explained() {
        let mut f = Find { query: "a(".into(), options: SearchOptions { mode: Mode::Regex, case_sensitive: false }, ..Default::default() };
        f.run(&terminal());
        assert!(f.error.is_some() && f.hits.is_empty());
    }
}
