//! Bounded per-unit log buffer, and the file that holds the full output of each unit.

// two places for logs: the screen keeps only the last lines, so the memory doesnt grow forever.
// the file keeps everything.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;

use crate::console::types::{LogLine, Stream};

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
        let name = log_name(unit);
        if !self.files.contains_key(&name) {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join(&name))?;
            self.files.insert(name.clone(), BufWriter::new(file));
        }
        let Some(file) = self.files.get_mut(&name) else {
            return Err(std::io::Error::other("log file was not opened"));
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
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{}.log", stem.trim_matches('-'))
}

// like a line at the bakery: new ones come in at the back, and when its full the front one has to
// leave. a VecDeque can do both ends fast, a normal Vec would have to move everything.
/// Keeps the newest cap lines of one unit.
#[derive(Debug)]
pub struct LogBuffer {
    lines: VecDeque<LogLine>,
    cap: NonZeroUsize,
}

impl LogBuffer {
    /// An empty buffer holding at most cap lines.
    pub fn new(cap: NonZeroUsize) -> Self {
        Self {
            lines: VecDeque::with_capacity(cap.get().min(1024)),
            cap,
        }
    }

    /// Appends, dropping the oldest line when full.
    pub fn push(&mut self, line: LogLine) {
        if self.lines.len() == self.cap.get() {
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
            .find(|&i| self.lines[i].text.to_lowercase().contains(&needle))
    }
}
