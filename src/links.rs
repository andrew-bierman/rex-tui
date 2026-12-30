//! Links in a rendered frame: OSC 8 hyperlinks, and URLs written out as plain text.
use crate::terminal::{Cell, Frame};
use std::ops::Range;

/// Schemes a link may open. Others (`file:` among them) would name something on this
/// machine while the output may come from a remote host, or run an arbitrary handler.
const SCHEMES: [&str; 4] = ["https", "http", "ftp", "mailto"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub uri: String,
    /// First and last cell it covers, as `row * cols + col` frame indices.
    pub start: usize,
    pub end: usize,
}

impl Frame {
    /// Every openable link on screen, in frame cell order, matching a cell-by-cell
    /// [`Self::link_at`] scan in a single pass per logical wrapped line.
    pub fn links(&self) -> Vec<Link> {
        let cols = usize::from(self.cols);
        let rows = usize::from(self.rows);
        if cols == 0 || rows == 0 || self.cells.is_empty() {
            return Vec::new();
        }
        let max_index = cols.saturating_mul(rows);
        let mut links = Vec::new();
        let mut cells: Vec<(usize, &Cell)> = Vec::new();
        let mut text = String::new();
        let mut offsets: Vec<usize> = Vec::new();
        let mut urls: Vec<Range<usize>> = Vec::new();
        let wrapped = |r: usize| self.wrapped.get(r).copied().unwrap_or(false);
        let mut first = 0;
        while first < self.cells.len() && first < rows {
            let mut last = first;
            while last + 1 < self.cells.len() && wrapped(last) {
                last += 1;
            }
            self.collect_line_links(
                cols,
                max_index,
                first,
                last,
                &mut cells,
                &mut text,
                &mut offsets,
                &mut urls,
                &mut links,
            );
            first = last + 1;
        }
        links
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_line_links<'a>(
        &'a self,
        cols: usize,
        max_index: usize,
        first: usize,
        last: usize,
        cells: &mut Vec<(usize, &'a Cell)>,
        text: &mut String,
        offsets: &mut Vec<usize>,
        urls: &mut Vec<Range<usize>>,
        links: &mut Vec<Link>,
    ) {
        let mut has_hyperlink = false;
        let mut has_colon = false;
        for row in &self.cells[first..=last] {
            for cell in row {
                if cell.spacer_tail {
                    continue;
                }
                has_hyperlink |= cell.link.is_some();
                has_colon |= cell.text.as_bytes().contains(&b':');
                if has_hyperlink && has_colon {
                    break;
                }
            }
            if has_hyperlink && has_colon {
                break;
            }
        }
        if !has_hyperlink && !has_colon {
            return;
        }

        cells.clear();
        for (offset, row) in self.cells[first..=last].iter().enumerate() {
            let row_base = (first + offset) * cols;
            for (c, cell) in row.iter().enumerate() {
                if !cell.spacer_tail {
                    cells.push((row_base + c, cell));
                }
            }
        }
        if cells.is_empty() {
            return;
        }
        let line_end = last * cols + cols - 1;
        let end_of =
            |cells: &[(usize, &Cell)], k: usize| cells.get(k + 1).map_or(line_end, |c| c.0 - 1);

        if !has_colon {
            let mut k = 0;
            while k < cells.len() && cells[k].0 < max_index {
                if let Some(target) = &cells[k].1.link {
                    let mut end = k + 1;
                    while end < cells.len() && cells[end].1.link.as_ref() == Some(target) {
                        end += 1;
                    }
                    if let Some(uri) = openable(target) {
                        links.push(Link {
                            uri,
                            start: cells[k].0,
                            end: end_of(cells, end - 1),
                        });
                    }
                    k = end;
                } else {
                    k += 1;
                }
            }
            return;
        }

        text.clear();
        offsets.clear();
        urls.clear();
        text.reserve(cells.len());
        offsets.reserve(cells.len());
        for (_, cell) in &*cells {
            offsets.push(text.len());
            text.push_str(if cell.text.is_empty() {
                " "
            } else {
                &cell.text
            });
        }
        find_urls_into(text, urls);

        let mut url_idx = 0;
        let mut k = 0;
        while k < cells.len() && cells[k].0 < max_index {
            if let Some(target) = &cells[k].1.link {
                let mut end = k + 1;
                while end < cells.len() && cells[end].1.link.as_ref() == Some(target) {
                    end += 1;
                }
                if let Some(uri) = openable(target) {
                    links.push(Link {
                        uri,
                        start: cells[k].0,
                        end: end_of(cells, end - 1),
                    });
                }
                k = end;
                continue;
            }
            let byte = offsets[k];
            while url_idx < urls.len() && urls[url_idx].end <= byte {
                url_idx += 1;
            }
            if let Some(found) = urls.get(url_idx).filter(|r| r.contains(&byte)) {
                let end = offsets.partition_point(|&o| o < found.end);
                if let Some(uri) = openable(&text[found.clone()]) {
                    let start = offsets.partition_point(|&o| o < found.start);
                    links.push(Link {
                        uri,
                        start: cells[start].0,
                        end: end_of(cells, end - 1),
                    });
                    k = end.max(k + 1);
                } else {
                    // The same plain-text URL fails `openable` for every non-hyperlink cell in `k..end`.
                    k += 1;
                    while k < end && cells[k].1.link.is_none() {
                        k += 1;
                    }
                }
                continue;
            }
            k += 1;
        }
    }

    /// The link drawn over cell `index` (`row * cols + col`), if it may be opened. An OSC 8
    /// hyperlink wins over text; a URL in text may continue across soft-wrapped rows.
    pub fn link_at(&self, index: usize) -> Option<Link> {
        let cols = self.cols as usize;
        let row = index.checked_div(cols)?;
        let col = index % cols;
        self.cells.get(row)?.get(col)?;
        let wrapped = |r: usize| self.wrapped.get(r).copied().unwrap_or(false);
        let mut first = row;
        while first > 0 && wrapped(first - 1) {
            first -= 1;
        }
        let mut last = row;
        while last + 1 < self.cells.len() && wrapped(last) {
            last += 1;
        }
        let mut head_col = col;
        while head_col > 0 && self.cells[row][head_col].spacer_tail {
            head_col -= 1;
        }
        let head_cell = &self.cells[row][head_col];
        if !head_cell.spacer_tail
            && head_cell.link.is_none()
            && !self.cells[first..=last].iter().any(|r| {
                r.iter()
                    .any(|cell| !cell.spacer_tail && cell.text.as_bytes().contains(&b':'))
            })
        {
            return None;
        }
        // The logical line, one entry per character: the second half of a wide one is skipped.
        let mut cells = Vec::with_capacity((last - first + 1) * cols);
        for (offset, line) in self.cells[first..=last].iter().enumerate() {
            let row_base = (first + offset) * cols;
            for (c, cell) in line.iter().enumerate() {
                if !cell.spacer_tail {
                    cells.push((row_base + c, cell));
                }
            }
        }
        let at = cells.iter().rposition(|&(i, _)| i <= index)?;
        // The last index a character covers, its wide tail included.
        let end_of = |k: usize| cells.get(k + 1).map_or(last * cols + cols - 1, |c| c.0 - 1);

        if let Some(target) = &cells[at].1.link {
            let uri = openable(target)?;
            let same = |(_, c): &(usize, &Cell)| c.link.as_ref() == Some(target);
            let start = cells[..at]
                .iter()
                .rposition(|c| !same(c))
                .map_or(0, |k| k + 1);
            let end = cells[at..]
                .iter()
                .position(|c| !same(c))
                .map_or(cells.len(), |k| at + k);
            return Some(Link {
                uri,
                start: cells[start].0,
                end: end_of(end - 1),
            });
        }

        let mut text = String::with_capacity(cells.len());
        let mut offsets = Vec::with_capacity(cells.len());
        for (_, cell) in &cells {
            offsets.push(text.len());
            text.push_str(if cell.text.is_empty() {
                " "
            } else {
                &cell.text
            });
        }
        let byte = offsets[at];
        let mut found_urls = Vec::new();
        find_urls_into(&text, &mut found_urls);
        let found = found_urls.into_iter().find(|r| r.contains(&byte))?;
        let start = offsets.partition_point(|&o| o < found.start);
        let end = offsets.partition_point(|&o| o < found.end);
        Some(Link {
            uri: openable(&text[found])?,
            start: cells[start].0,
            end: end_of(end - 1),
        })
    }
}

/// `uri` normalised, if it parses and its scheme may be opened.
fn openable(uri: &str) -> Option<String> {
    let url = url::Url::parse(uri).ok()?;
    SCHEMES
        .contains(&url.scheme())
        .then(|| url.as_str().to_owned())
}

/// Match one of the supported plain-text URL prefixes ending at or spanning `colon`.
fn match_prefix_at_colon(bytes: &[u8], from: usize, colon: usize) -> Option<(usize, usize)> {
    let avail = colon.saturating_sub(from);
    if bytes.get(colon + 1..colon + 3) == Some(b"//") {
        if avail >= 5 && bytes[colon - 5..colon].eq_ignore_ascii_case(b"https") {
            return Some((colon - 5, 8));
        }
        if avail >= 4 && bytes[colon - 4..colon].eq_ignore_ascii_case(b"http") {
            return Some((colon - 4, 7));
        }
        if avail >= 3 && bytes[colon - 3..colon].eq_ignore_ascii_case(b"ftp") {
            return Some((colon - 3, 6));
        }
    }
    if avail >= 6 && bytes[colon - 6..colon].eq_ignore_ascii_case(b"mailto") {
        return Some((colon - 6, 7));
    }
    None
}

/// Byte ranges of the URLs written in `text`, appended to `found`.
fn find_urls_into(text: &str, found: &mut Vec<Range<usize>>) {
    let bytes = text.as_bytes();
    let mut from = 0;
    let mut scan = 0;
    while let Some(rel) = memchr::memchr(b':', &bytes[scan..]) {
        let colon = scan + rel;
        let Some((start, prefix_len)) = match_prefix_at_colon(bytes, from, colon) else {
            scan = colon + 1;
            continue;
        };
        let body = start + prefix_len;
        let end = trim(
            text,
            start,
            text[body..].find(stops).map_or(text.len(), |i| body + i),
        );
        let word_start = !text[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        if word_start && end > body {
            found.push(start..end);
        }
        from = end.max(body);
        scan = from;
    }
}

/// Characters that end a URL in text: spacing, quotes and angle brackets that commonly
/// enclose one, and box drawing that frames one in a TUI.
fn stops(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '<' | '>' | '"' | '\'' | '`')
        || ('\u{2500}'..='\u{259f}').contains(&c)
}

/// The end of `text[start..end]` without sentence punctuation or an unmatched closing
/// bracket after it, so `(see https://a.example/x_(y)).` keeps only the URL.
fn trim(text: &str, start: usize, mut end: usize) -> usize {
    while let Some(c) = text[start..end].chars().next_back() {
        let open = match c {
            ')' => '(',
            ']' => '[',
            '}' => '{',
            '.' | ',' | ';' | ':' | '!' | '?' => {
                end -= 1;
                continue;
            }
            _ => break,
        };
        let url = &text[start..end];
        if url.matches(c).count() <= url.matches(open).count() {
            break;
        }
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Renderer;
    use ghostty_vt::{Terminal, TerminalOptions};

    fn frame(cols: u16, rows: u16, output: &str) -> Frame {
        let mut terminal = Terminal::new(TerminalOptions {
            cols,
            rows,
            max_scrollback: 0,
        })
        .unwrap();
        terminal.vt_write(output.as_bytes());
        Renderer::new().unwrap().frame(&terminal).unwrap()
    }

    fn uri_at(frame: &Frame, row: usize, col: usize) -> Option<String> {
        frame
            .link_at(row * frame.cols as usize + col)
            .map(|l| l.uri)
    }

    #[test]
    fn text_urls_end_before_trailing_punctuation_and_unmatched_brackets() {
        let f = frame(
            80,
            3,
            "see (https://en.example.org/wiki/A_(b)). Then\r\n\
             [doc](http://a.example/x?y=1&z=2), \"ftp://f.example/p\"\r\n\
             xhttps://no.example mailto:me@example.org!",
        );
        let wiki = Some("https://en.example.org/wiki/A_(b)".to_owned());
        assert_eq!(uri_at(&f, 0, 5), wiki);
        assert_eq!(uri_at(&f, 0, 37), wiki, "last character of the URL");
        assert_eq!(uri_at(&f, 0, 38), None, "the closing bracket after it");
        assert_eq!(uri_at(&f, 0, 3), None);
        assert_eq!(uri_at(&f, 1, 6), Some("http://a.example/x?y=1&z=2".into()));
        assert_eq!(uri_at(&f, 1, 33), None, "the comma after it");
        assert_eq!(uri_at(&f, 1, 37), Some("ftp://f.example/p".into()));
        assert_eq!(uri_at(&f, 2, 3), None, "a scheme inside a word");
        assert_eq!(uri_at(&f, 2, 25), Some("mailto:me@example.org".into()));
    }

    #[test]
    fn a_text_url_continues_across_soft_wrapped_rows_only() {
        let f = frame(10, 6, "go https://a.example/long\r\nhttps://b.example/");
        let link = f.link_at(10 + 4).expect("link on the wrapped row");
        assert_eq!(link.uri, "https://a.example/long");
        assert_eq!((link.start, link.end), (3, 2 * 10 + 4));
        let link = f.link_at(3 * 10).expect("the next line's own URL");
        assert_eq!(link.uri, "https://b.example/");
        assert_eq!((link.start, link.end), (3 * 10, 4 * 10 + 7));
    }

    #[test]
    fn hyperlinks_cover_their_cells_and_only_open_web_schemes() {
        let f = frame(
            40,
            2,
            "a \x1b]8;;https://h.example/x\x1b\\here\x1b]8;;\x1b\\ b\r\n\
             \x1b]8;;file:///etc/passwd\x1b\\file\x1b]8;;\x1b\\",
        );
        let link = f.link_at(3).expect("hyperlink");
        assert_eq!(link.uri, "https://h.example/x");
        assert_eq!((link.start, link.end), (2, 5));
        assert_eq!(f.link_at(6), None);
        assert_eq!(uri_at(&f, 1, 1), None);
    }

    fn scan_via_link_at(frame: &Frame) -> Vec<Link> {
        let mut links = Vec::new();
        let mut index = 0;
        let total = usize::from(frame.cols) * usize::from(frame.rows);
        while index < total {
            if let Some(link) = frame.link_at(index) {
                index = link.end.saturating_add(1).max(index + 1);
                links.push(link);
            } else {
                index += 1;
            }
        }
        links
    }

    #[test]
    fn frame_links_matches_cell_by_cell_link_at_scan() {
        let cases = [
            (
                80,
                6,
                "plain line without colons\r\n\
                 time 12:34:56 and foo:http://a.example/x and HTTPS://UPPER.EXAMPLE/B_(1).\r\n\
                 xhttps://no.example ftp://f.example/p mailto:me@example.org! mailto://ok.example\r\n\
                 \x1b]8;;https://osc.example/1\x1b\\https://shown.example\x1b]8;;\x1b\\ \
                 \x1b]8;;file:///etc/passwd\x1b\\https://masked.example\x1b]8;;\x1b\\\r\n\
                 \x1b]8;;https://part.example\x1b\\http\x1b]8;;\x1b\\s://split.example/path \
                 \x1b]8;;file:///bad\x1b\\http\x1b]8;;\x1b\\s://after-bad.example/path\r\n\
                 界\x1b]8;;https://wide.example\x1b\\界a\x1b]8;;\x1b\\ 界 https://bad-[host/x https://good.example/",
            ),
            (
                10,
                8,
                "go https://a.example/long\r\n\
                 \x1b]8;;https://wrap.example\x1b\\wrapped-hyperlink-label\x1b]8;;\x1b\\\r\n\
                 https://b.example/",
            ),
            (40, 2, "no links here at all\r\njust 12:34 and ://"),
        ];
        for (index, (cols, rows, output)) in cases.into_iter().enumerate() {
            let f = frame(cols, rows, output);
            let links = f.links();
            if index == 0 {
                assert!(links.len() >= 8, "expected mixed links, got {links:?}");
            }
            assert_eq!(links, scan_via_link_at(&f), "output={output:?}");
        }
    }

    #[test]
    fn empty_and_no_link_frames_return_no_links() {
        let f = frame(20, 2, "hello world\r\nsecond line");
        assert!(f.links().is_empty());
        assert_eq!(f.link_at(0), None);
        assert_eq!(f.link_at(25), None);

        let mut zero_cols = f.clone();
        zero_cols.cols = 0;
        assert!(zero_cols.links().is_empty());
        assert_eq!(zero_cols.link_at(0), None);

        let mut zero_rows = f;
        zero_rows.rows = 0;
        assert!(zero_rows.links().is_empty());
    }
}
