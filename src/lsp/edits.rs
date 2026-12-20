//! Unchanged runs link saved UTF-8 byte spans to the live editor buffer.
//! No parsing or inference takes place when applying a text change.
use super::positions;
use mlc_syntax::lexer::without_utf8_bom;
use serde_json::Value;
use std::{collections::HashMap, ops::Range, path::PathBuf};

#[derive(Clone, Copy)]
struct Run {
    saved: usize,
    live: usize,
    len: usize,
}

pub struct Buffer {
    path: Option<PathBuf>,
    saved: String,
    pub text: String,
    runs: Vec<Run>,
}

impl Buffer {
    pub fn open(uri: &str) -> Self {
        let path = positions::path(uri).and_then(|p| p.canonicalize().ok());
        let saved = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let text = without_utf8_bom(&saved).to_owned();
        let runs = vec![Run {
            saved: saved.len() - text.len(),
            live: 0,
            len: text.len(),
        }];
        Self {
            path,
            saved,
            text,
            runs,
        }
    }

    pub fn dirty(&self) -> bool {
        self.text != without_utf8_bom(&self.saved)
    }

    pub fn change(&mut self, change: &Value) -> Option<()> {
        let replacement = change["text"].as_str()?;
        if change["range"].is_null() {
            self.full(without_utf8_bom(replacement));
        } else {
            let range = &change["range"];
            let start = positions::offset(&self.text, &range["start"])?;
            let end = positions::offset(&self.text, &range["end"])?;
            self.text.get(start..end)?;
            self.splice(start..end, replacement);
        }
        Some(())
    }

    pub fn full(&mut self, text: &str) {
        let prefix = common(self.text.chars(), text.chars());
        let suffix = common(
            self.text[prefix..].chars().rev(),
            text[prefix..].chars().rev(),
        );
        self.splice(
            prefix..self.text.len() - suffix,
            &text[prefix..text.len() - suffix],
        );
    }

    fn splice(&mut self, range: Range<usize>, insert: &str) {
        if &self.text[range.clone()] == insert {
            return;
        }
        self.text.replace_range(range.clone(), insert);
        if !self.dirty() {
            self.runs = vec![Run {
                saved: self.saved.len() - self.text.len(),
                live: 0,
                len: self.text.len(),
            }];
            return;
        }
        let mut runs: Vec<Run> = Vec::with_capacity(self.runs.len() + 1);
        for run in &self.runs {
            let end = run.live + run.len;
            if run.live < range.start {
                runs.push(Run {
                    len: end.min(range.start) - run.live,
                    ..*run
                });
            }
            if end > range.end {
                let start = run.live.max(range.end);
                let right = Run {
                    saved: run.saved + (start - run.live),
                    live: start - range.len() + insert.len(),
                    len: end - start,
                };
                if let Some(last) = runs.last_mut()
                    && last.saved + last.len == right.saved
                    && last.live + last.len == right.live
                {
                    last.len += right.len;
                } else {
                    runs.push(right);
                }
            }
        }
        self.runs = runs;
    }

    fn forward(&self, range: Range<usize>) -> Option<Range<usize>> {
        let i = self
            .runs
            .partition_point(|r| r.saved <= range.start)
            .checked_sub(1)?;
        let r = self.runs[i];
        if range.end > r.saved + r.len {
            return None;
        }
        let start = r.live + (range.start - r.saved);
        Some(start..start + range.len())
    }
    fn reverse(&self, offset: usize) -> Option<usize> {
        let i = self
            .runs
            .partition_point(|r| r.live <= offset)
            .checked_sub(1)?;
        let r = self.runs[i];
        (offset < r.live + r.len).then(|| r.saved + (offset - r.live))
    }
    pub fn map_range(&self, range: &Value) -> Option<Value> {
        let start = positions::offset(&self.saved, &range["start"])?;
        let end = positions::offset(&self.saved, &range["end"])?;
        let mapped = self.forward(start..end)?;
        Some(positions::range(&self.text, mapped.start, mapped.end))
    }
}

fn common(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b)
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum()
}

pub struct View<'a> {
    pub text: &'a str,
    buffer: Option<&'a Buffer>,
    bom: usize,
}
impl<'a> View<'a> {
    pub fn new(saved: &'a str, buffer: Option<&'a Buffer>) -> Self {
        let buffer = buffer.filter(|b| b.dirty());
        let bom = buffer.map_or(0, |b| b.saved.len() - without_utf8_bom(&b.saved).len());
        let bom = bom.saturating_sub(saved.len() - without_utf8_bom(saved).len());
        Self {
            text: buffer.map_or(saved, |b| &b.text),
            buffer,
            bom,
        }
    }
    pub fn project(&self, span: Range<usize>) -> Option<Range<usize>> {
        match self.buffer {
            None => Some(span),
            Some(b) => b.forward(span.start + self.bom..span.end + self.bom),
        }
    }
    pub fn cursor(&self, position: &Value) -> Option<usize> {
        let offset = positions::offset(self.text, position)?;
        match self.buffer {
            None => Some(offset),
            Some(b) => b.reverse(offset)?.checked_sub(self.bom),
        }
    }
}

pub fn location(buffers: &HashMap<String, Buffer>, location: &mut Value) -> bool {
    let Some(uri) = location["uri"].as_str() else {
        return true;
    };
    let buffer = buffers.get(uri).or_else(|| {
        let path = positions::path(uri)?.canonicalize().ok()?;
        buffers.values().find(|b| b.path.as_ref() == Some(&path))
    });
    if let Some(buffer) = buffer.filter(|b| b.dirty()) {
        let Some(range) = buffer.map_range(&location["range"]) else {
            return false;
        };
        location["range"] = range;
    }
    true
}
