//! Bounded command output. Complete decoded output is kept locally whenever anything is omitted.

mod smart;

use crate::config;
use crate::util;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

pub const MAX_LINE_CHARS: usize = 2000;
const LINE_CUT_MARK: &str = "…[line truncated]";
/// Explicit --full JSON still has a bounded in-memory representation; the full log remains available.
const JSON_FULL_CAP: usize = 1024 * 1024;

#[derive(Clone, Copy)]
pub struct Limits {
    pub head_lines: usize,
    pub head_bytes: usize,
    pub tail_lines: usize,
    pub tail_bytes: usize,
}

pub const SINGLE: Limits = Limits {
    head_lines: 100,
    head_bytes: 16 * 1024,
    tail_lines: 100,
    tail_bytes: 16 * 1024,
};
pub const PER_PEER: Limits = Limits {
    head_lines: 50,
    head_bytes: 8 * 1024,
    tail_lines: 50,
    tail_bytes: 8 * 1024,
};

fn prefix_chars(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

fn prefix_bytes(s: &str, n: usize) -> &str {
    let mut end = n.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Clip a line, preserving its newline when the byte budget permits it. The omitted count is characters.
pub fn clip_line_bytes(text: &str, max_chars: usize, max_bytes: usize) -> (String, usize) {
    let newline = text.ends_with('\n');
    let body = if newline {
        &text[..text.len() - 1]
    } else {
        text
    };
    let chars = body.chars().count();
    if chars <= max_chars && text.len() <= max_bytes {
        return (text.to_string(), 0);
    }
    let nl = if newline && max_bytes > 0 { "\n" } else { "" };
    let mark = if max_bytes >= LINE_CUT_MARK.len() + nl.len() {
        LINE_CUT_MARK
    } else {
        ""
    };
    let room = max_bytes.saturating_sub(mark.len() + nl.len());
    let prefix = prefix_bytes(prefix_chars(body, max_chars), room);
    let omitted = chars - prefix.chars().count() + usize::from(newline && nl.is_empty());
    (format!("{prefix}{mark}{nl}"), omitted)
}

pub fn clip_line(text: &str, max_chars: usize) -> (String, usize) {
    clip_line_bytes(text, max_chars, usize::MAX)
}

struct Line {
    chunks: Vec<(bool, String)>,
    bytes: usize,
    kept_source_bytes: usize,
}

/// A bounded line buffer plus a rolling head/tail. stdout and stderr share one budget in every mode.
/// The sink receives completed head lines; finish flushes an unterminated line and returns the tail.
pub struct HeadTail {
    lim: Limits,
    smart: Option<Box<smart::Smart>>,
    head_lines: usize,
    head_bytes: usize,
    head_done: bool,
    tail: VecDeque<Line>,
    tail_bytes: usize,
    cur: Vec<(bool, String)>,
    cur_chars: usize,
    cur_source_bytes: usize,
    cur_kept_bytes: usize,
    cur_err: bool,
    pub omitted: usize,
    pub omitted_bytes: usize,
}

impl HeadTail {
    #[cfg(test)]
    pub fn new(lim: Limits) -> Self {
        Self::with_smart(lim, false)
    }

    pub fn is_smart(&self) -> bool {
        self.smart.is_some()
    }

    pub fn with_smart(lim: Limits, smart: bool) -> Self {
        Self {
            lim,
            smart: smart.then(|| Box::new(smart::Smart::default())),
            head_lines: 0,
            head_bytes: 0,
            head_done: false,
            tail: VecDeque::new(),
            tail_bytes: 0,
            cur: Vec::new(),
            cur_chars: 0,
            cur_source_bytes: 0,
            cur_kept_bytes: 0,
            cur_err: false,
            omitted: 0,
            omitted_bytes: 0,
        }
    }

    pub fn truncated(&self) -> bool {
        self.omitted_bytes > 0 || self.omitted > 0
    }

    fn append(&mut self, is_err: bool, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some((err, last)) = self.cur.last_mut() {
            if *err == is_err {
                last.push_str(text);
                return;
            }
        }
        self.cur.push((is_err, text.to_string()));
    }

    pub fn feed(&mut self, is_err: bool, text: &str, sink: &mut impl FnMut(bool, &str)) {
        for piece in text.split_inclusive('\n') {
            let newline = piece.ends_with('\n');
            let body = if newline {
                &piece[..piece.len() - 1]
            } else {
                piece
            };
            self.cur_err = is_err;
            self.cur_source_bytes += body.len();
            let keep = prefix_chars(body, MAX_LINE_CHARS.saturating_sub(self.cur_chars));
            self.cur_chars += keep.chars().count();
            self.cur_kept_bytes += keep.len();
            self.append(is_err, keep);
            if let Some(smart) = &mut self.smart {
                if keep.len() < body.len() {
                    smart.overflow(&self.cur, is_err, &body[keep.len()..]);
                }
            }
            if newline {
                self.push_line(true, sink);
            }
        }
    }

    fn push_line(&mut self, newline: bool, sink: &mut impl FnMut(bool, &str)) {
        let cut = self.cur_source_bytes > self.cur_kept_bytes;
        let mut source_kept = self.cur_kept_bytes + usize::from(newline);
        let source_total = self.cur_source_bytes + usize::from(newline);
        if let Some(smart) = &mut self.smart {
            smart.push(
                std::mem::take(&mut self.cur),
                self.cur_err,
                newline,
                source_total,
                cut,
                self.lim,
            );
            self.cur_chars = 0;
            self.cur_source_bytes = 0;
            self.cur_kept_bytes = 0;
            return;
        }
        // A single retained line must fit either byte window, even for custom tiny limits.
        let line_budget = if self.head_done {
            self.lim.tail_bytes
        } else {
            self.lim.head_bytes.max(self.lim.tail_bytes)
        };
        let suffix_bytes = usize::from(newline) + if cut { LINE_CUT_MARK.len() } else { 0 };
        if self.cur_kept_bytes + suffix_bytes > line_budget {
            let room = line_budget.saturating_sub(LINE_CUT_MARK.len() + usize::from(newline));
            let mut remaining = room;
            let mut kept = 0;
            for (_, chunk) in &mut self.cur {
                let n = prefix_bytes(chunk, remaining).len();
                chunk.truncate(n);
                remaining -= n;
                kept += n;
            }
            self.cur.retain(|(_, s)| !s.is_empty());
            self.cur_kept_bytes = kept;
            source_kept = kept + usize::from(newline && line_budget > 0);
        }
        let needs_mark = self.cur_source_bytes > self.cur_kept_bytes;
        let room = line_budget.saturating_sub(self.cur_kept_bytes + usize::from(newline));
        if needs_mark && room >= LINE_CUT_MARK.len() {
            self.append(self.cur_err, LINE_CUT_MARK);
        }
        if newline && line_budget > 0 {
            self.append(self.cur_err, "\n");
        }
        let raw_kept_bytes = self.cur_kept_bytes;
        let mut chunks = std::mem::take(&mut self.cur);
        let bytes = chunks.iter().map(|(_, s)| s.len()).sum::<usize>();
        self.omitted_bytes += source_total.saturating_sub(source_kept);
        self.cur_chars = 0;
        self.cur_source_bytes = 0;
        self.cur_kept_bytes = 0;
        if !self.head_done
            && self.head_lines < self.lim.head_lines
            && self.head_bytes + bytes <= self.lim.head_bytes
        {
            self.head_lines += 1;
            self.head_bytes += bytes;
            for (err, chunk) in chunks {
                sink(err, &chunk);
            }
            if self.head_lines >= self.lim.head_lines || self.head_bytes == self.lim.head_bytes {
                self.head_done = true;
            }
            return;
        }
        self.head_done = true;
        // A line first encountered at the head's byte boundary may be larger than the tail budget.
        if bytes > self.lim.tail_bytes {
            let mut room = self.lim.tail_bytes;
            let mut retained_source = 0;
            for (_, s) in &mut chunks {
                let n = prefix_bytes(s, room).len();
                s.truncate(n);
                room -= n;
                retained_source += n;
            }
            let retained_source = retained_source.min(raw_kept_bytes)
                + usize::from(newline && retained_source == bytes);
            self.omitted_bytes += source_kept - retained_source;
            source_kept = retained_source;
        }
        let bytes = chunks.iter().map(|(_, s)| s.len()).sum::<usize>();
        self.tail_bytes += bytes;
        self.tail.push_back(Line {
            chunks,
            bytes,
            kept_source_bytes: source_kept,
        });
        while self.tail.len() > self.lim.tail_lines || self.tail_bytes > self.lim.tail_bytes {
            if let Some(line) = self.tail.pop_front() {
                self.tail_bytes -= line.bytes;
                self.omitted += 1;
                self.omitted_bytes += line.kept_source_bytes;
            }
        }
    }

    pub fn finish(&mut self) -> Vec<(bool, String)> {
        let mut last_head = Vec::new();
        if self.cur_source_bytes > 0 {
            self.push_line(false, &mut |err, text| {
                last_head.push((err, text.to_string()))
            });
        }
        if let Some(smart) = &mut self.smart {
            let (chunks, lines, bytes) = std::mem::take(smart).finish(self.lim);
            self.omitted = lines;
            self.omitted_bytes = bytes;
            return chunks;
        }
        last_head.extend(self.tail.drain(..).flat_map(|line| line.chunks));
        self.tail_bytes = 0;
        last_head
    }
}

/// Clip a complete stream. The second return value counts wholly omitted lines; byte omissions
/// (including long-line cuts) are included in the notice even when that line count is zero.
#[cfg(test)]
pub fn clip_text(chunks: &[&str], lim: Limits, log: Option<&str>) -> (String, usize) {
    let mut ht = HeadTail::new(lim);
    let mut out = String::new();
    for c in chunks {
        ht.feed(false, c, &mut |_, s| out.push_str(s));
    }
    let tail = ht.finish();
    if ht.truncated() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&omit_note(ht.omitted, ht.omitted_bytes, log));
        out.push('\n');
    }
    for (_, line) in tail {
        out.push_str(&line);
    }
    (out, ht.omitted)
}

pub fn omit_note(omitted: usize, bytes: usize, log: Option<&str>) -> String {
    let suffix = log.map_or_else(
        || "; no complete local copy".to_string(),
        |p| format!(", full output: {p}"),
    );
    format!("[agent-cli-x: {omitted} lines omitted ({bytes} bytes){suffix}]")
}

/// Only publish a path when every decoded byte made it to disk.
pub(super) struct LocalLog {
    path: PathBuf,
    file: std::io::Result<File>,
    bytes: u64,
}

impl LocalLog {
    pub(super) fn new(peer: &str) -> Self {
        let dir = config::home_dir().join("logs");
        util::prune_older_than(&dir, 7);
        let path = dir.join(format!(
            "{}-{peer}-{}.log",
            util::compact_ts(),
            util::random_hex(6)
        ));
        let file = fs::create_dir_all(dir).and_then(|_| File::create_new(&path));
        Self {
            path,
            file,
            bytes: 0,
        }
    }

    pub(super) fn write(&mut self, text: &str) {
        self.bytes += text.len() as u64;
        if let Ok(file) = &mut self.file {
            if let Err(e) = file.write_all(text.as_bytes()) {
                self.file = Err(e);
            }
        }
    }

    pub(super) fn finish(self, keep: bool) -> (Option<String>, Option<String>) {
        if !keep {
            if self.file.is_ok() {
                drop(self.file);
                let _ = fs::remove_file(self.path);
            }
            return (None, None);
        }
        let result = self.file.and_then(|f| {
            f.sync_all()?;
            if fs::metadata(&self.path)?.len() != self.bytes {
                return Err(std::io::Error::other("log size changed"));
            }
            Ok(())
        });
        match result {
            Ok(()) => (Some(self.path.to_string_lossy().into_owned()), None),
            Err(e) => (
                None,
                Some(format!(
                    "full log unavailable: {e}; check log directory and free space"
                )),
            ),
        }
    }
}

/// Single-peer JSON and grouped output both cap --full in memory.
/// A cut inside a UTF-8 character must not splice in a later chunk.
#[derive(Default)]
pub(super) struct FullBudget {
    kept: usize,
    pub omitted_lines: usize,
    pub omitted_bytes: usize,
}

impl FullBudget {
    pub fn take<'a>(&mut self, text: &'a str, cap: usize) -> &'a str {
        let room = if self.omitted_bytes == 0 {
            cap.saturating_sub(self.kept)
        } else {
            0
        };
        let keep = prefix_bytes(text, room);
        self.kept += keep.len();
        let cut = &text[keep.len()..];
        self.omitted_bytes += cut.len();
        self.omitted_lines += cut.matches('\n').count();
        keep
    }
}

pub struct ExecOutput {
    json: bool,
    full: bool,
    ht: HeadTail,
    json_out: String,
    json_err: String,
    budget: FullBudget,
    log: LocalLog,
    /// 附加到 JSON 结果的字段（如 exec --out 的文件信息）
    extra: serde_json::Map<String, Value>,
}

impl ExecOutput {
    pub fn set_extra(&mut self, key: &str, v: Value) {
        self.extra.insert(key.to_string(), v);
    }

    pub fn new(json: bool, full: bool, smart: bool, peer: &str) -> Self {
        Self {
            json,
            full,
            ht: HeadTail::with_smart(SINGLE, smart),
            json_out: String::new(),
            json_err: String::new(),
            budget: FullBudget::default(),
            log: LocalLog::new(peer),
            extra: serde_json::Map::new(),
        }
    }

    pub fn feed(&mut self, is_err: bool, text: &str) {
        self.log.write(text);
        if self.full {
            if !self.json {
                emit(is_err, text);
                return;
            }
            let keep = self.budget.take(text, JSON_FULL_CAP);
            if is_err {
                self.json_err.push_str(keep);
            } else {
                self.json_out.push_str(keep);
            }
        } else if self.json {
            let (out, err) = (&mut self.json_out, &mut self.json_err);
            self.ht.feed(is_err, text, &mut |e, s| {
                if e {
                    err.push_str(s)
                } else {
                    out.push_str(s)
                }
            });
        } else {
            self.ht.feed(is_err, text, &mut emit);
        }
    }

    pub fn finish(mut self, exit: &Value) -> i32 {
        let code = exit["code"].as_i64().unwrap_or(-1) as i32;
        let timed_out = exit["timed_out"].as_bool().unwrap_or(false);
        let tail = if self.full {
            Vec::new()
        } else {
            self.ht.finish()
        };
        let omitted = self.ht.omitted + self.budget.omitted_lines;
        let omitted_bytes = self.ht.omitted_bytes + self.budget.omitted_bytes;
        let truncated = self.ht.truncated() || self.budget.omitted_bytes > 0;
        let (log, log_error) = self.log.finish(truncated);
        if let Some(err) = log_error {
            if self.json {
                self.extra.insert("log_error".into(), json!(err));
            } else {
                eprintln!("[agent-cli-x: {err}]");
            }
        }
        if self.json {
            if truncated && !self.ht.is_smart() {
                if !self.json_out.is_empty() && !self.json_out.ends_with('\n') {
                    self.json_out.push('\n');
                }
                // Keep the gap visible for existing consumers. The recovery
                // path and exact byte count already have dedicated JSON fields.
                self.json_out.push_str(&format!(
                    "[agent-cli-x: {omitted} lines omitted ({omitted_bytes} bytes)]"
                ));
                self.json_out.push('\n');
            }
            for (err, text) in tail {
                if err {
                    self.json_err.push_str(&text);
                } else {
                    self.json_out.push_str(&text);
                }
            }
            let mut v = json!({
                "exit_code": code, "timed_out": timed_out, "ms": exit["ms"],
                "stdout": self.json_out, "stderr": self.json_err, "truncated": truncated,
                "omitted_lines": omitted, "omitted_bytes": omitted_bytes,
                "log": log,
            });
            if let Some(o) = v.as_object_mut() {
                o.extend(std::mem::take(&mut self.extra));
            }
            println!("{v}");
        } else {
            if truncated {
                eprintln!("\n{}", omit_note(omitted, omitted_bytes, log.as_deref()));
            }
            for (err, line) in tail {
                emit(err, &line);
            }
            if timed_out {
                eprintln!("[agent-cli-x: command timed out, process tree killed]");
            }
        }
        let _ = std::io::stdout().flush();
        if timed_out {
            104
        } else {
            code
        }
    }
}

pub fn emit(is_err: bool, s: &str) {
    if is_err {
        let mut e = std::io::stderr().lock();
        let _ = e.write_all(s.as_bytes());
        let _ = e.flush();
    } else {
        let mut o = std::io::stdout().lock();
        let _ = o.write_all(s.as_bytes());
        let _ = o.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_title_budget_uses_the_shared_unicode_clipper() {
        let text = "窗口".repeat(300);
        let (clipped, omitted) = clip_line(&text, crate::desktop::TITLE_CHARS);
        assert_eq!(omitted, 600 - crate::desktop::TITLE_CHARS);
        assert!(clipped.ends_with(LINE_CUT_MARK));
        assert!(clipped.len() <= crate::desktop::TITLE_CHARS * 3 + LINE_CUT_MARK.len());
        assert_eq!(clipped.lines().count(), 1);
    }

    fn run(lim: Limits, text: &str) -> (String, usize) {
        clip_text(&[text], lim, None)
    }

    const SMALL: Limits = Limits {
        head_lines: 3,
        head_bytes: 16 * 1024,
        tail_lines: 2,
        tail_bytes: 16 * 1024,
    };

    #[test]
    fn short_output_untouched() {
        let (s, n) = run(SMALL, "a\nb\nc\n");
        assert_eq!(s, "a\nb\nc\n");
        assert_eq!(n, 0);
    }

    #[test]
    fn keeps_head_and_tail() {
        let text: String = (1..=10).map(|i| format!("{i}\n")).collect();
        let (s, n) = run(SMALL, &text);
        assert_eq!(n, 5);
        assert!(s.starts_with("1\n2\n3\n[agent-cli-x: 5 lines omitted (10 bytes)"));
        assert!(s.ends_with("9\n10\n"));
    }

    #[test]
    fn byte_budget_limits_tail() {
        let lim = Limits {
            head_lines: 1,
            head_bytes: 1024,
            tail_lines: 100,
            tail_bytes: 10,
        };
        let text: String = (0..20).map(|_| "xxxx\n").collect();
        let (s, n) = run(lim, &text);
        // 尾部 10 字节只容得下 2 行 "xxxx\n"
        assert_eq!(n, 17);
        assert!(s.ends_with("]\nxxxx\nxxxx\n"));
    }

    #[test]
    fn long_line_cut_in_head_and_tail() {
        let long = "y".repeat(MAX_LINE_CHARS + 50);
        let text = format!("{long}\nm1\nm2\nm3\nm4\n{long}\n");
        let (s, _) = run(SMALL, &text);
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines[0].ends_with(LINE_CUT_MARK));
        assert_eq!(
            lines[0].chars().count(),
            MAX_LINE_CHARS + LINE_CUT_MARK.chars().count()
        );
        assert!(lines.last().unwrap().ends_with(LINE_CUT_MARK));
    }

    #[test]
    fn long_line_split_across_chunks() {
        let a = "z".repeat(MAX_LINE_CHARS - 10);
        let b = "z".repeat(100);
        let (s, _) = clip_text(&[&a, &b, "\nok\n"], SMALL, None);
        let first = s.lines().next().unwrap();
        assert_eq!(
            first.chars().count(),
            MAX_LINE_CHARS + LINE_CUT_MARK.chars().count()
        );
        assert!(s.contains("\nok\n"));
    }

    #[test]
    fn full_budget_keeps_a_contiguous_utf8_prefix() {
        let mut budget = FullBudget::default();
        assert_eq!(budget.take("ok汉", 4), "ok");
        assert_eq!(budget.take("x\n", 4), "");
        assert_eq!(budget.omitted_bytes, 5);
        assert_eq!(budget.omitted_lines, 1);
    }

    #[test]
    fn a_single_cut_line_counts_as_truncated() {
        let text = "x".repeat(5000);
        let mut ht = HeadTail::new(SINGLE);
        let mut out = String::new();
        ht.feed(false, &text, &mut |_, s| out.push_str(s));
        for (_, s) in ht.finish() {
            out.push_str(&s);
        }
        assert!(ht.truncated());
        assert_eq!(ht.omitted, 0);
        assert_eq!(ht.omitted_bytes, 3000);
        assert!(out.ends_with(LINE_CUT_MARK));
        assert_eq!(out.chars().count(), 2000 + LINE_CUT_MARK.chars().count());
    }

    #[test]
    fn byte_windows_are_strict_and_utf8_safe() {
        let limits = Limits {
            head_lines: 100,
            head_bytes: 33,
            tail_lines: 100,
            tail_bytes: 17,
        };
        let mut ht = HeadTail::new(limits);
        let mut head = String::new();
        for _ in 0..100 {
            ht.feed(
                false,
                "汉字汉字汉字汉字汉字汉字汉字\n",
                &mut |_, s| head.push_str(s),
            );
        }
        let tail: String = ht.finish().into_iter().map(|(_, s)| s).collect();
        assert!(head.len() <= limits.head_bytes);
        assert!(tail.len() <= limits.tail_bytes);
        assert!(ht.truncated());
    }

    #[test]
    fn huge_unterminated_input_keeps_a_bounded_buffer() {
        let mut ht = HeadTail::new(PER_PEER);
        let piece = "z".repeat(16384);
        for _ in 0..1000 {
            ht.feed(false, &piece, &mut |_, _| {});
        }
        assert_eq!(ht.cur_kept_bytes, 2000);
        assert!(ht.cur.iter().map(|(_, s)| s.len()).sum::<usize>() <= 2000);
        let tail = ht.finish();
        assert!(ht.truncated());
        assert!(tail.into_iter().map(|(_, s)| s.len()).sum::<usize>() < 8192);
    }

    #[test]
    fn clip_line_respects_both_character_and_byte_limits() {
        let (line, omitted) = clip_line_bytes(&format!("{}\n", "汉".repeat(3000)), 2000, 64);
        assert!(line.len() <= 64);
        assert!(line.ends_with('\n'));
        assert!(omitted > 0);
        assert!(line.contains(LINE_CUT_MARK));
        assert_eq!(clip_line("abc\n", 3), ("abc\n".into(), 0));
        let (line, omitted) = clip_line_bytes("汉字\n", 2, 1);
        assert_eq!(line, "\n");
        assert_eq!(omitted, 2);
        assert_eq!(clip_line_bytes("\n", 1, 0), (String::new(), 1));
    }

    #[test]
    fn byte_omissions_count_source_bytes_without_markers() {
        let text = "汉".repeat(3000) + "\n";
        let limits = Limits {
            head_lines: 1,
            head_bytes: 32,
            tail_lines: 1,
            tail_bytes: 8,
        };
        let mut ht = HeadTail::new(limits);
        let mut head = String::new();
        ht.feed(false, &text, &mut |_, s| head.push_str(s));
        for (_, s) in ht.finish() {
            head.push_str(&s);
        }
        let kept_source = head.replace(LINE_CUT_MARK, "").len();
        assert_eq!(ht.omitted_bytes, text.len() - kept_source);
    }

    #[test]
    fn failed_or_short_writes_never_publish_a_complete_log() {
        let path = std::env::temp_dir().join(format!("acx-write-{}.log", util::random_hex(8)));
        let mut log = LocalLog {
            file: File::create_new(&path),
            path: path.clone(),
            bytes: 0,
        };
        log.write("first line\n");
        log.file.as_ref().unwrap().set_len(1).unwrap();
        let (full, err) = log.finish(true);
        assert!(full.is_none() && err.is_some());
        let mut log = LocalLog {
            file: File::open(&path),
            path: path.clone(),
            bytes: 0,
        };
        log.write("can't write to a read-only handle");
        let (full, err) = log.finish(true);
        assert!(full.is_none() && err.is_some());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_single_cut_line_preserves_the_complete_local_log() {
        let log_path =
            std::env::temp_dir().join(format!("agent-cli-x-output-{}.log", util::random_hex(8)));
        let log = File::create(&log_path).unwrap();
        let mut output = ExecOutput {
            json: true,
            full: false,
            ht: HeadTail::new(SINGLE),
            json_out: String::new(),
            json_err: String::new(),
            budget: FullBudget::default(),
            log: LocalLog {
                file: Ok(log),
                bytes: 0,
                path: log_path.clone(),
            },
            extra: serde_json::Map::new(),
        };
        let text = "x".repeat(5000) + "\n";
        output.feed(false, &text);
        assert_eq!(output.finish(&json!({"code": 0})), 0);
        assert_eq!(fs::read_to_string(&log_path).unwrap(), text);
        fs::remove_file(log_path).unwrap();
    }

    fn smart_view(parts: &[(bool, &str)], limits: Limits) -> (String, String, usize, usize) {
        let mut ht = HeadTail::with_smart(limits, true);
        for &(err, data) in parts {
            ht.feed(err, data, &mut |_, _| panic!("premature output"));
        }
        let (mut out, mut err) = (String::new(), String::new());
        for (e, s) in ht.finish() {
            if e {
                err.push_str(&s);
            } else {
                out.push_str(&s);
            }
        }
        assert!(out.len() + err.len() <= limits.head_bytes + limits.tail_bytes);
        assert!(out.lines().count() + err.lines().count() <= limits.head_lines + limits.tail_lines);
        (out, err, ht.omitted, ht.omitted_bytes)
    }

    #[test]
    fn smart_folds_only_exact_adjacent_complete_lines_on_one_stream() {
        let (out, err, rows, bytes) = smart_view(
            &[
                (false, "step 1\nste"),
                (false, "p 1\nstep 2\nstep 1\n"),
                (true, "step 1\nstep 1\n"),
                (false, "step 1\nstep 1"),
            ],
            SINGLE,
        );
        assert_eq!(out, "[L1 ×2] step 1\nstep 2\nstep 1\nstep 1\nstep 1");
        assert_eq!(err, "[L5 ×2] step 1\n");
        assert_eq!((rows, bytes), (2, 14));
        let text = format!("{}A\n{}B\n", "a".repeat(2800), "a".repeat(2800));
        let (out, _, rows, _) = smart_view(&[(false, &text)], SINGLE);
        assert_eq!(rows, 0);
        assert!(out.contains("A\n") && out.ends_with("B\n") && !out.contains('×'));
    }

    #[test]
    fn smart_keeps_context_under_warning_pressure_and_respects_both_budgets() {
        let noise = (0..600)
            .map(|n| format!("WARNING {n}\n"))
            .collect::<String>();
        let evidence = "step 20\nworker 14\nTraceback\n  File \"main.py\", line 91\nCaused by: Exception\n  at Foo.java:10\nnote\n";
        for lim in [SINGLE, PER_PEER] {
            let (out, err, rows, bytes) =
                smart_view(&[(false, &noise), (true, evidence), (false, &noise)], lim);
            assert!(err.contains(evidence), "{err}");
            assert!(out.starts_with("WARNING 0\n") && out.ends_with("WARNING 599\n"));
            assert_eq!(
                rows,
                1200 + evidence.lines().count() - lim.head_lines - lim.tail_lines
            );
            assert!(bytes > 0);
            let wide = (0..700)
                .map(|i| format!("{i} {}\n", "汉".repeat(400)))
                .collect::<String>();
            let (_, err, _, _) = smart_view(
                &[(false, &wide), (true, "ERROR: only\n"), (false, &wide)],
                lim,
            );
            assert!(err.contains("ERROR: only"));
        }
    }

    #[test]
    fn smart_long_utf8_line_keeps_diagnostic_and_tail_with_exact_source_counts() {
        for n in [580, 592, 1500, 7000, 30000] {
            let before = format!("start {}ERR", "汉".repeat(n));
            let after = format!("OR: 中文!{}end\n", "π".repeat(2300));
            let (out, _, rows, bytes) = smart_view(&[(false, &before), (false, &after)], SINGLE);
            assert!(
                out.starts_with("start ") && out.contains("ERROR: 中文!") && out.ends_with("end\n"),
                "n={n}"
            );
            assert!(out.chars().count() <= MAX_LINE_CHARS);
            assert_eq!(rows, 0);
            assert_eq!(
                bytes,
                before.len() + after.len() - out.replace(LINE_CUT_MARK, "").len()
            );
        }
    }

    #[test]
    fn smart_non_diagnostic_output_retains_head_and_tail() {
        let s = (1..=1000)
            .map(|i| format!("item {i}\n"))
            .collect::<String>();
        let (out, _, rows, _) = smart_view(&[(false, &s)], SINGLE);
        assert!(out.contains("item 100\n") && out.contains("item 901\n"));
        assert!(!out.contains("item 500\n"));
        assert_eq!(rows, 800);
    }

    #[test]
    fn mixed_streams_share_one_head_tail_budget() {
        let mut ht = HeadTail::new(PER_PEER);
        let mut head = Vec::new();
        let row = "x".repeat(200) + "\n";
        for n in 0..200 {
            ht.feed(n % 2 == 0, &row, &mut |err, text| {
                head.push((err, text.to_string()))
            });
        }
        let tail = ht.finish();
        assert!(head.iter().map(|(_, s)| s.len()).sum::<usize>() <= PER_PEER.head_bytes);
        assert!(tail.iter().map(|(_, s)| s.len()).sum::<usize>() <= PER_PEER.tail_bytes);
        assert!(head.iter().any(|(err, _)| *err));
        assert!(head.iter().any(|(err, _)| !*err));
        assert!(ht.truncated());
    }
}
