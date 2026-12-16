//! Source files: bytes, BOM handling, lossy UTF-8 decode, CR/LF/CRLF-aware
//! `LineIndex`, and `Pos` (arch §6.1).
//!
//! Offsets are byte offsets into [`Source::text`]. Output positions are
//! 1-based lines and 1-based columns in Unicode code points (SARIF
//! `columnKind: unicodeCodePoints`).

use std::io::Read;
use std::path::Path;

/// How many leading bytes are checked for NUL to call a file binary.
pub const BINARY_SNIFF: usize = 8 * 1024;

/// A loaded text file.
#[derive(Debug, Clone)]
pub struct Source {
    /// Decoded text, without a UTF-8 BOM.
    pub text: String,
    /// A UTF-8 BOM was stripped (file offsets = text offsets + 3).
    pub bom: bool,
    /// The file was not valid UTF-8 and was decoded lossily: line numbers are
    /// exact, columns may shift, so findings lose one confidence step.
    pub lossy: bool,
    pub lines: LineIndex,
}

/// Why a file was not loaded. Not an error: reported in the coverage footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Skip {
    /// NUL byte in the first [`BINARY_SNIFF`] bytes.
    Binary,
    /// Larger than the size cap (checked again after reading).
    TooLarge,
    /// Not a regular file at read time.
    NotRegular,
    /// The read failed.
    Unreadable,
}

impl Skip {
    pub fn as_str(self) -> &'static str {
        match self {
            Skip::Binary => "binary",
            Skip::TooLarge => "too-large",
            Skip::NotRegular => "not-regular",
            Skip::Unreadable => "unreadable",
        }
    }
}

impl Source {
    /// Build from raw bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Source, Skip> {
        let sniff = &bytes[..bytes.len().min(BINARY_SNIFF)];
        if memchr0(sniff) {
            return Err(Skip::Binary);
        }
        let bom = bytes.starts_with(b"\xEF\xBB\xBF");
        let body = if bom { bytes[3..].to_vec() } else { bytes };
        let (text, lossy) = match String::from_utf8(body) {
            Ok(s) => (s, false),
            Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), true),
        };
        let lines = LineIndex::new(&text);
        Ok(Source {
            text,
            bom,
            lossy,
            lines,
        })
    }

    /// Read `path` with a size cap. The length is checked before and after
    /// reading, so a file that grows during the scan is still capped (T2, T3).
    pub fn load(path: &Path, max_bytes: u64) -> Result<Source, Skip> {
        let meta = std::fs::symlink_metadata(path).map_err(|_| Skip::Unreadable)?;
        if !meta.file_type().is_file() {
            return Err(Skip::NotRegular);
        }
        if meta.len() > max_bytes {
            return Err(Skip::TooLarge);
        }
        let file = std::fs::File::open(path).map_err(|_| Skip::Unreadable)?;
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Skip::Unreadable)?;
        if bytes.len() as u64 > max_bytes {
            return Err(Skip::TooLarge);
        }
        Source::from_bytes(bytes)
    }

    /// Position of a byte offset (clamped to the text).
    pub fn pos(&self, offset: usize) -> Pos {
        self.lines.pos(&self.text, offset)
    }
}

fn memchr0(b: &[u8]) -> bool {
    b.contains(&0)
}

/// 1-based line and column (column in Unicode code points).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub line: u32,
    pub column: u32,
}

/// Start offsets of every line. LF, CRLF and a lone CR all end a line, and
/// `\r` is never part of line content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> LineIndex {
        let b = text.as_bytes();
        let mut starts = vec![0];
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'\n' => starts.push(i + 1),
                b'\r' if b.get(i + 1) == Some(&b'\n') => {
                    starts.push(i + 2);
                    i += 1;
                }
                b'\r' => starts.push(i + 1),
                _ => {}
            }
            i += 1;
        }
        LineIndex { starts }
    }

    /// Number of lines (a trailing terminator starts an empty last line).
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// 0-based line containing `offset`.
    pub fn line_of(&self, offset: usize) -> usize {
        self.starts.partition_point(|&s| s <= offset) - 1
    }

    /// Byte range of 0-based `line`'s content, terminator excluded.
    pub fn line_range(&self, text: &str, line: usize) -> std::ops::Range<usize> {
        let start = self.starts[line];
        let mut end = self.starts.get(line + 1).copied().unwrap_or(text.len());
        let b = text.as_bytes();
        if end > start && b[end - 1] == b'\n' {
            end -= 1;
        }
        if end > start && b[end - 1] == b'\r' {
            end -= 1;
        }
        start..end
    }

    pub fn pos(&self, text: &str, offset: usize) -> Pos {
        let offset = floor_boundary(text, offset.min(text.len()));
        let line = self.line_of(offset);
        let column = text[self.starts[line]..offset].chars().count() + 1;
        Pos {
            line: (line + 1) as u32,
            column: column as u32,
        }
    }
}

/// Largest char boundary <= `i` (std's `floor_char_boundary` needs 1.91; MSRV 1.90).
fn floor_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(b: &[u8]) -> Source {
        Source::from_bytes(b.to_vec()).unwrap()
    }

    #[test]
    fn lf_crlf_and_lone_cr_end_lines() {
        let s = src(b"a\nbb\r\nccc\rd");
        assert_eq!(s.lines.len(), 4);
        let content: Vec<&str> = (0..4)
            .map(|l| &s.text[s.lines.line_range(&s.text, l)])
            .collect();
        assert_eq!(content, ["a", "bb", "ccc", "d"]);
        assert_eq!(s.pos(s.text.find('d').unwrap()), Pos { line: 4, column: 1 });
        assert_eq!(
            s.pos(s.text.find("cc").unwrap() + 1),
            Pos { line: 3, column: 2 }
        );
    }

    #[test]
    fn trailing_newline_starts_empty_last_line() {
        let s = src(b"x\n");
        assert_eq!(s.lines.len(), 2);
        assert_eq!(s.pos(2), Pos { line: 2, column: 1 });
    }

    #[test]
    fn columns_count_code_points() {
        let s = src("é✓ git".as_bytes());
        assert_eq!(
            s.pos(s.text.find("git").unwrap()),
            Pos { line: 1, column: 4 }
        );
        // inside a multibyte char: clamps to its start
        assert_eq!(s.pos(1), Pos { line: 1, column: 1 });
    }

    #[test]
    fn bom_is_stripped_and_flagged() {
        let s = src(b"\xEF\xBB\xBFgit init\n");
        assert!(s.bom && !s.lossy);
        assert_eq!(s.text, "git init\n");
    }

    #[test]
    fn invalid_utf8_is_lossy_with_exact_lines() {
        let s = src(b"a\xff\nb\n");
        assert!(s.lossy);
        assert_eq!(s.pos(s.text.find('b').unwrap()).line, 2);
    }

    #[test]
    fn nul_in_sniff_window_is_binary() {
        assert_eq!(
            Source::from_bytes(b"ab\0cd".to_vec()).unwrap_err(),
            Skip::Binary
        );
        let mut late = vec![b'a'; BINARY_SNIFF];
        late.push(0);
        assert!(
            Source::from_bytes(late).is_ok(),
            "NUL past the window is text"
        );
    }

    #[test]
    fn load_caps_size_and_rejects_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("f.sh");
        std::fs::write(&f, b"git init\n").unwrap();
        assert!(Source::load(&f, 100).is_ok());
        assert_eq!(Source::load(&f, 3).unwrap_err(), Skip::TooLarge);
        assert_eq!(Source::load(dir.path(), 100).unwrap_err(), Skip::NotRegular);
        assert_eq!(
            Source::load(&dir.path().join("missing"), 100).unwrap_err(),
            Skip::Unreadable
        );
    }
}
