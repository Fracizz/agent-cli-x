//! Keep diagnostics on the peer. Only static labels and a line number may
//! reach the audit log. Even a regex match can contain paths or credentials.
use crate::error::AppError;
use regex::Regex;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(in crate::server) struct Diagnostic {
    #[serde(skip)]
    pub(super) reason: &'static str,
    pub(super) source: &'static str,
    pub(super) line: usize,
    pub(super) rule: &'static str,
    pub(super) snippet: &'static str,
}

impl Diagnostic {
    pub(in crate::server) fn error(&self) -> AppError {
        super::denied(self.reason)
    }
}

// Track byte offsets through the scanner and count lines just once on denial.
#[derive(Debug)]
pub(super) struct Hit {
    reason: &'static str,
    rule: &'static str,
    snippet: &'static str,
    offset: usize,
}

pub(super) type Check<T> = Result<T, Hit>;

impl Hit {
    // Some patterns consume the whitespace before a token, even a newline.
    pub(super) fn token_start(m: regex::Match<'_>) -> usize {
        m.end() - m.as_str().trim_start().len()
    }

    pub(super) fn new(
        reason: &'static str,
        rule: &'static str,
        snippet: &'static str,
        offset: usize,
    ) -> Self {
        Self {
            reason,
            rule,
            snippet,
            offset,
        }
    }

    pub(super) fn in_slice(mut self, parent: &str, part: &str) -> Self {
        self.offset += part.as_ptr() as usize - parent.as_ptr() as usize;
        self
    }

    // Invocation aliases and option filtering rewrite a prefix only.
    pub(super) fn before_prefix_change(mut self, original: &str, normalized: &str) -> Self {
        self.offset = original
            .len()
            .saturating_sub(normalized.len() - self.offset);
        self
    }

    // Map an offset in replace_all(input, "") back to the original input.
    pub(super) fn before_removal(mut self, input: &str, removed: &Regex) -> Self {
        for m in removed.find_iter(input) {
            if m.start() > self.offset {
                break;
            }
            self.offset += m.len();
        }
        self
    }

    pub(super) fn locate(self, source: &'static str, input: &str) -> Diagnostic {
        let line = 1 + input.as_bytes()[..self.offset]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        Diagnostic {
            reason: self.reason,
            source,
            line,
            rule: self.rule,
            snippet: self.snippet,
        }
    }
}
