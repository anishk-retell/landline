use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub struct Editor {
    pub text: String,
    cursor: usize,
    history: Vec<String>,
    browsing: Option<usize>,
    draft: String,
}

pub struct Layout<'a> {
    pub rows: Vec<&'a str>,
    pub row: usize,
    pub col: usize,
}

impl Editor {
    pub fn at_end(&self) -> bool {
        self.cursor == self.text.len()
    }

    pub fn mention_query(&self) -> Option<&str> {
        crate::group::query(&self.text, self.cursor).map(|(_, query)| query)
    }

    pub fn insert_mention(&mut self, name: &str) {
        if let Some((range, _)) = crate::group::query(&self.text, self.cursor) {
            self.cursor = range.start;
            self.text.replace_range(range, "");
        } else if self.cursor > 0 && !self.text[..self.cursor].ends_with(char::is_whitespace) {
            self.insert(" ");
        }
        self.insert(&format!("@{name}"));
        let rest = &self.text[self.cursor..];
        if rest.starts_with(' ') {
            self.cursor += 1;
        } else if rest.is_empty() || rest.starts_with(crate::group::handle_char) {
            self.insert(" ");
        }
    }

    pub fn remember(&mut self, text: &str) {
        if self.history.last().is_none_or(|s| s != text) {
            self.history.push(text.to_owned());
        }
    }

    pub fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
        self.browsing = None;
    }

    pub fn insert_skill(&mut self, name: &str) {
        let mention = if self.cursor == 0 {
            format!("{}{name} ", super::commands::skill_prefix(name))
        } else if self.text[..self.cursor].ends_with(char::is_whitespace) {
            format!("${name} ")
        } else {
            format!(" ${name} ")
        };
        self.insert(&mention);
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.browsing = None;
        std::mem::take(&mut self.text)
    }

    pub fn insert(&mut self, input: &str) {
        let text = input
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "    ");
        let text: String = text
            .chars()
            .filter(|ch| !ch.is_control() || *ch == '\n')
            .collect();
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
        self.browsing = None;
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.cursor
            + self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }

    fn browse(&mut self, up: bool) {
        let index = if up {
            if self.browsing.is_none() {
                self.draft = self.text.clone();
            }
            self.browsing
                .unwrap_or(self.history.len())
                .saturating_sub(1)
        } else if let Some(index) = self.browsing {
            index + 1
        } else {
            return;
        };
        if let Some(text) = self.history.get(index) {
            self.set(text.clone());
            self.browsing = Some(index);
        } else {
            self.set(self.draft.clone());
        }
    }

    fn vertical(&mut self, up: bool, width: usize) {
        let layout = self.layout(width);
        let row = if up {
            layout.row.checked_sub(1)
        } else {
            Some(layout.row + 1)
        };
        if let Some(target) = row.and_then(|row| layout.rows.get(row)) {
            let start = target.as_ptr() as usize - self.text.as_ptr() as usize;
            let mut column = 0;
            let mut cursor = start;
            for grapheme in target.graphemes(true) {
                column += grapheme.width();
                if column > layout.col {
                    break;
                }
                cursor += grapheme.len();
            }
            self.cursor = cursor;
        } else {
            self.browse(up);
        }
    }

    pub fn key(&mut self, key: KeyEvent, width: usize) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            Char('a') if ctrl => self.cursor = 0,
            Char('e') if ctrl => self.cursor = self.text.len(),
            Char('u') if ctrl => {
                self.text.drain(..self.cursor);
                self.cursor = 0;
            }
            Char('k') if ctrl => self.text.truncate(self.cursor),
            Char('w') if ctrl => {
                let start = self.text[..self.cursor]
                    .trim_end()
                    .rfind(char::is_whitespace)
                    .map_or(0, |i| i + self.text[i..].chars().next().unwrap().len_utf8());
                self.text.drain(start..self.cursor);
                self.cursor = start;
            }
            Char('j') if ctrl => self.insert("\n"),
            Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.insert(&ch.to_string())
            }
            Left => self.cursor = self.prev(),
            Right => self.cursor = self.next(),
            Home => self.cursor = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1),
            End => {
                self.cursor += self.text[self.cursor..]
                    .find('\n')
                    .unwrap_or(self.text.len() - self.cursor)
            }
            Up => self.vertical(true, width),
            Down => self.vertical(false, width),
            Backspace => {
                let from = self.prev();
                self.text.drain(from..self.cursor);
                self.cursor = from;
            }
            Delete => {
                self.text.drain(self.cursor..self.next());
            }
            Enter => self.insert("\n"),
            _ => {}
        }
    }

    pub fn layout(&self, width: usize) -> Layout<'_> {
        let width = width.max(2);
        let mut rows = Vec::new();
        let (mut start, mut column) = (0, 0);
        let (mut row, mut col) = (0, 0);
        for (index, grapheme) in self.text.grapheme_indices(true) {
            let w = grapheme.width();
            if grapheme != "\n" && (column + w > width || column == width) {
                rows.push(&self.text[start..index]);
                start = index;
                column = 0;
            }
            if index == self.cursor {
                row = rows.len();
                col = column;
            }
            if grapheme == "\n" {
                rows.push(&self.text[start..index]);
                start = index + 1;
                column = 0;
            } else {
                column += w;
            }
        }
        if column == width {
            rows.push(&self.text[start..]);
            start = self.text.len();
            column = 0;
        }
        if self.at_end() {
            row = rows.len();
            col = column;
        }
        rows.push(&self.text[start..]);
        Layout { rows, row, col }
    }
}
