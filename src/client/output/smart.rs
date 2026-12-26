//! Optional log view. HeadTail supplies bounded lines and the same shared
//! stdout/stderr budget. Keep samples in memory, never reread the log file.
use super::{prefix_chars, Limits, LINE_CUT_MARK, MAX_LINE_CHARS};
use regex::Regex;
use std::collections::VecDeque;
use std::sync::LazyLock;

static ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u:error|exception|traceback|panic|fatal|fail(ed|ure)?\b|caused by|denied|timed? out|timeout|segfault)|错误|异常|失败|超时").unwrap()
});
static WARNING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u:\bwarn(ing)?\b)|警告").unwrap());
static FRAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*(at\s+\S+|file "|-->|stack backtrace|[0-9]+:\s+\S+)"#).unwrap()
});

type Chunks = Vec<(bool, String)>;

#[derive(Default)]
struct LongLine {
    window: String,
    hit: String,
    hit_start: usize,
    window_start: usize,
    mixed: bool,
}

fn suffix_chars(s: &str, n: usize) -> &str {
    s.char_indices()
        .rev()
        .nth(n)
        .map_or(s, |(i, c)| &s[i + c.len_utf8()..])
}

impl LongLine {
    // The first 600 chars are always kept. Search the middle in overlapping
    // windows so even a diagnostic split across frames can survive a cut.
    fn scan(&mut self, last: bool) {
        if !self.hit.is_empty() {
            return;
        }
        if let Some(m) = ERROR.find(&self.window) {
            let before = suffix_chars(&self.window[..m.start()], 60);
            let after = prefix_chars(&self.window[m.start()..], 500);
            if last || after.chars().count() == 500 {
                self.hit_start = self.window_start + m.start() - before.len();
                self.hit = format!("{before}{after}");
            }
        }
    }

    fn feed(&mut self, mut text: &str) {
        while !text.is_empty() {
            let part = prefix_chars(text, 1500);
            self.window.push_str(part);
            text = &text[part.len()..];
            if self.window.len() > 6000 {
                self.scan(false);
                let tail = suffix_chars(&self.window, 800);
                self.window_start += self.window.len() - tail.len();
                self.window = tail.to_owned();
            }
        }
    }

    fn clip(mut self, line: &mut String) -> usize {
        self.scan(true);
        let head = prefix_chars(line, 600);
        let tail = suffix_chars(&self.window, 700);
        let tail_start = self.window_start + self.window.len() - tail.len();
        let middle_start = head.len().saturating_sub(self.hit_start);
        let middle_end = tail_start
            .saturating_sub(self.hit_start)
            .min(self.hit.len());
        let middle = self.hit.get(middle_start..middle_end).unwrap_or_default();
        let kept = head.len() + middle.len() + tail.len();
        *line = if middle.is_empty() {
            format!("{head}{LINE_CUT_MARK}{tail}")
        } else {
            // Do not split a diagnostic with a marker if its excerpt
            // happens to overlap the opening or closing section.
            let left = if self.hit_start > head.len() {
                LINE_CUT_MARK
            } else {
                ""
            };
            let right = if self.hit_start + self.hit.len() < tail_start {
                LINE_CUT_MARK
            } else {
                ""
            };
            format!("{head}{left}{middle}{right}{tail}")
        };
        kept
    }
}

struct Row {
    chunks: Chunks,
    number: usize,
    count: usize,
    kept: usize,
    cut: bool,
    priority: usize,
}

impl Row {
    fn classify(&self) -> usize {
        let has = |re: &Regex| self.chunks.iter().any(|(_, s)| re.is_match(s));
        if has(&ERROR) {
            3
        } else if has(&FRAME) {
            2
        } else if has(&WARNING) {
            1
        } else {
            0
        }
    }

    fn annotate(&mut self) {
        if self.count <= 1 {
            return;
        }
        let prefix = format!("[L{} ×{}] ", self.number, self.count);
        let text = &mut self.chunks[0].1;
        let newline = text.ends_with('\n');
        let body = text.strip_suffix('\n').unwrap_or(text);
        let room = MAX_LINE_CHARS - prefix.chars().count();
        if body.chars().count() > room {
            let keep = prefix_chars(body, room - LINE_CUT_MARK.chars().count());
            self.kept -= body.len() - keep.len();
            *text = format!("{keep}{LINE_CUT_MARK}{}", if newline { "\n" } else { "" });
        }
        text.insert_str(0, &prefix);
    }
}

// Cap each priority independently. A flood of warnings or ordinary progress
// must never evict an error. Retain both the first and most recent examples.
#[derive(Default)]
struct Samples {
    first: Vec<Row>,
    last: VecDeque<Row>,
}

impl Samples {
    fn add(&mut self, row: Row, lim: Limits) {
        if self.first.len() < lim.head_lines {
            self.first.push(row);
        } else {
            self.last.push_back(row);
            if self.last.len() > lim.tail_lines {
                self.last.pop_front();
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Smart {
    long: Option<LongLine>,
    pending: VecDeque<Row>,
    samples: [Samples; 4],
    following: usize,
    lines: usize,
    bytes: usize,
}

impl Smart {
    pub(super) fn overflow(&mut self, prefix: &Chunks, err: bool, text: &str) {
        let long = self.long.get_or_insert_with(|| {
            let mut line = LongLine::default();
            if let [(stream, s)] = prefix.as_slice() {
                line.mixed = *stream != err;
                line.window_start = prefix_chars(s, 540).len();
                line.feed(&s[line.window_start..]);
            } else {
                line.mixed = true;
            }
            line
        });
        long.mixed |= prefix.first().is_some_and(|(stream, _)| *stream != err);
        if !long.mixed {
            long.feed(text);
        }
    }

    pub(super) fn push(
        &mut self,
        mut chunks: Chunks,
        err: bool,
        newline: bool,
        bytes: usize,
        cut: bool,
        lim: Limits,
    ) {
        self.lines += 1;
        self.bytes += bytes;
        let mut kept = bytes;
        if let Some(long) = self.long.take() {
            if long.mixed {
                kept = chunks.iter().map(|(_, s)| s.len()).sum::<usize>() + usize::from(newline);
                chunks.push((err, LINE_CUT_MARK.into()));
            } else {
                kept = long.clip(&mut chunks[0].1) + usize::from(newline);
            }
        }
        if newline {
            match chunks.last_mut() {
                Some((stream, text)) if *stream == err => text.push('\n'),
                _ => chunks.push((err, "\n".into())),
            }
        }
        // Never compare clipped prefixes or merge across streams.
        if !cut && chunks.len() == 1 {
            if let Some(prev) = self.pending.back_mut() {
                if !prev.cut && prev.chunks == chunks {
                    prev.count += 1;
                    return;
                }
            }
        }
        let mut row = Row {
            chunks,
            number: self.lines,
            count: 1,
            kept,
            cut,
            priority: 0,
        };
        row.priority = row.classify();
        if row.priority == 3 {
            for prev in &mut self.pending {
                prev.priority = prev.priority.max(2);
            }
            self.following = 3;
        } else if self.following > 0 {
            row.priority = row.priority.max(2);
            self.following -= 1;
        }
        self.pending.push_back(row);
        if self.pending.len() > 2 {
            self.store(lim);
        }
    }

    fn store(&mut self, lim: Limits) {
        let mut row = self.pending.pop_front().unwrap();
        row.annotate();
        self.samples[row.priority].add(row, lim);
    }

    pub(super) fn finish(mut self, lim: Limits) -> (Chunks, usize, usize) {
        while !self.pending.is_empty() {
            self.store(lim);
        }
        let mut rows: Vec<_> = self
            .samples
            .into_iter()
            .flat_map(|s| s.first.into_iter().chain(s.last))
            .collect();
        let mut room = lim.head_bytes + lim.tail_bytes;
        let mut slots = lim.head_lines + lim.tail_lines;
        // Always give the first diagnostic a slot, even if the opening
        // and final rows together would leave too little room for it.
        let first_error = rows.iter().find(|r| r.priority == 3).map(|r| r.number);
        rows.sort_by_key(|r| {
            let distance = (r.number - 1).min(self.lines - (r.number + r.count - 1));
            (
                Some(r.number) != first_error,
                distance != 0,
                std::cmp::Reverse(r.priority),
                distance,
            )
        });
        let mut omitted = self.lines;
        let mut bytes = self.bytes;
        rows.retain(|r| {
            let size = r.chunks.iter().map(|(_, s)| s.len()).sum::<usize>();
            if slots == 0 || size > room {
                return false;
            }
            slots -= 1;
            room -= size;
            omitted -= 1;
            bytes -= r.kept;
            true
        });
        rows.sort_by_key(|r| r.number);
        let mut chunks = Vec::new();
        let mut next = 1;
        for row in rows {
            if row.number > next && row.count == 1 {
                let mark = format!("[L{}] ", row.number);
                if mark.len() <= room
                    && mark.len()
                        + row
                            .chunks
                            .iter()
                            .map(|(_, s)| s.chars().count())
                            .sum::<usize>()
                        <= MAX_LINE_CHARS
                {
                    room -= mark.len();
                    chunks.push((row.chunks[0].0, mark));
                }
            }
            next = row.number + row.count;
            chunks.extend(row.chunks);
        }
        (chunks, omitted, bytes)
    }
}
