//! Bounded per-unit log buffer, and the file that holds the full output of each unit.

// two places for logs: the screen keeps only the last lines, so the memory doesnt grow forever.
// the file keeps everything.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;

use crate::console::types::{LogLine, Stream};

/// The most lines a buffer makes room for before it has any.
const INITIAL_CAPACITY: usize = 1024;

/// Persists console output in one file per unit. The file is unbounded.
#[derive(Debug)]
pub struct LogWriter {
    dir: PathBuf,
    files: HashMap<String, BufWriter<File>>,
}

impl LogWriter {
    /// Creates the log directory if it does not exist.
    pub fn new(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            files: HashMap::new(),
        })
    }

    /// Appends and flushes one line to the log file of the unit.
    pub fn append(&mut self, unit: &str, line: &LogLine) -> std::io::Result<()> {
        let file = match self.files.entry(log_name(unit)) {
            Entry::Occupied(open) => open.into_mut(),
            Entry::Vacant(slot) => {
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.dir.join(slot.key()))?;
                slot.insert(BufWriter::new(file))
            }
        };
        let stream = match line.stream {
            Stream::Out => "out",
            Stream::Err => "err",
            Stream::Meta => "meta",
        };
        writeln!(
            file,
            "{} {stream} {}",
            line.at.format("%Y-%m-%dT%H:%M:%S%:z"),
            line.text
        )?;
        file.flush()
    }
}

/// A unit id turned into a filename. The id of an ad-hoc task is a whole command line.
fn log_name(unit: &str) -> String {
    let stem: String = unit
        .chars()
        .map(|character| match character {
            '-' | '_' => character,
            _ if character.is_ascii_alphanumeric() => character,
            _ => '-',
        })
        .collect();
    format!("{}.log", stem.trim_matches('-'))
}

// like a line at the bakery: new ones come in at the back, and when its full the front one has to
// leave. a VecDeque can do both ends fast, a normal Vec would have to move everything.
/// Keeps the newest max_lines lines of one unit.
#[derive(Debug)]
pub struct LogBuffer {
    lines: VecDeque<LogLine>,
    max_lines: NonZeroUsize,
}

impl LogBuffer {
    /// An empty buffer holding at most max_lines lines.
    pub fn new(max_lines: NonZeroUsize) -> Self {
        Self {
            lines: VecDeque::with_capacity(max_lines.get().min(INITIAL_CAPACITY)),
            max_lines,
        }
    }

    /// Appends, dropping the oldest line when full.
    pub fn push(&mut self, line: LogLine) {
        if self.lines.len() == self.max_lines.get() {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Lines, oldest first.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = &LogLine> {
        self.lines.iter()
    }

    /// Number of lines held.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether nothing has been captured.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Drops everything.
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    // goes around: after the last line comes the first again. the % count does that.
    /// Index of the next line containing needle, case-insensitively, after from.
    pub fn find(&self, needle: &str, from: usize, backwards: bool) -> Option<usize> {
        if needle.is_empty() || self.lines.is_empty() {
            return None;
        }
        let needle = needle.to_lowercase();
        let count = self.lines.len();
        (1..=count)
            .map(|step| {
                if backwards {
                    (from + count - step % count) % count
                } else {
                    (from + step) % count
                }
            })
            .find(|&index| self.lines[index].text.to_lowercase().contains(&needle))
    }
}
