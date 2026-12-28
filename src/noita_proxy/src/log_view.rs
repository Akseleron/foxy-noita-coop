//! Bounded log previews. Never rewrite, truncate, or remove the user's logs.
//!
//! The game replaces logger.txt on restart. Keep its previous previews in RAM,
//! but never reopen a file on every repaint or lay out a whole log as one edit.
use crate::lang::tr;
use arboard::Clipboard;
use eframe::egui::{self, RichText, ScrollArea, Slider, TextStyle, Ui};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const POLL: Duration = Duration::from_millis(500);
const MAX_FILES: usize = 4;
const TAIL: usize = 256 * 1024;
const OVERLAP: usize = 64;
const MAX_ROWS: usize = 4096;
const MAX_ROW_BYTES: usize = 2048;

#[derive(Default)]
pub(crate) struct LogView {
    path: PathBuf,
    last_poll: Option<Instant>,
    modified: Option<SystemTime>,
    offset: u64,
    raw: Vec<u8>,
    previews: VecDeque<Preview>,
    selected: usize,
    unavailable: bool,
    copy_failed: bool,
}

struct Preview {
    text: String,
    rows: Vec<usize>,
    partial: bool,
}

impl Preview {
    fn new(raw: &[u8], offset: u64) -> Self {
        let partial = offset > raw.len() as u64;
        // If a line straddles the byte limit, omit the incomplete first line
        // unless it would leave us with no text (one giant line).
        let start = if partial {
            raw.iter()
                .position(|b| *b == b'\n')
                .filter(|i| *i + 1 < raw.len())
                .map_or(0, |i| i + 1)
        } else {
            0
        };
        let text = String::from_utf8_lossy(&raw[start..]).into_owned();
        let mut rows = VecDeque::with_capacity(MAX_ROWS);
        let mut dropped = false;
        let mut at = 0;
        while at < text.len() {
            if rows.len() == MAX_ROWS {
                rows.pop_front();
                dropped = true;
            }
            rows.push_back(at);
            let stop = text.floor_char_boundary((at + MAX_ROW_BYTES).min(text.len()));
            at = text[at..stop].find('\n').map_or(stop, |i| at + i + 1);
        }
        let mut rows: Vec<_> = rows.into();
        rows.push(text.len());
        Self {
            text,
            rows,
            partial: partial || dropped,
        }
    }

    fn shown(&self) -> &str {
        &self.text[self.rows[0]..]
    }

    fn line(&self, n: usize) -> &str {
        self.text[self.rows[n]..self.rows[n + 1]].trim_end_matches(['\n', '\r'])
    }
}

impl LogView {
    pub fn poll(&mut self, path: &Path, now: Instant) {
        if self.path != path {
            *self = Self {
                path: path.into(),
                ..Self::default()
            };
        }
        if self
            .last_poll
            .is_some_and(|then| now.duration_since(then) < POLL)
        {
            return;
        }
        self.last_poll = Some(now);
        self.unavailable = self.refresh().is_err();
    }

    fn refresh(&mut self) -> io::Result<()> {
        // Avoid blocking on pipes if a user accidentally points the proxy to
        // a directory with a non-regular logger.txt.
        let meta = self.path.symlink_metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other("not a file"));
        }
        let modified = meta.modified().ok();
        let size = meta.len();
        if modified.is_some()
            && self.modified == modified
            && size == self.offset
            && !self.unavailable
        {
            return Ok(());
        }
        let mut file = File::open(&self.path)?;
        let mut fresh = self.previews.is_empty() || size < self.offset;
        if !fresh && !self.raw.is_empty() {
            // A replacement can have an identical size and footer. Only pay
            // for a whole tail comparison when the length didn't change.
            let n = if size == self.offset {
                self.raw.len()
            } else {
                self.raw.len().min(OVERLAP)
            };
            file.seek(SeekFrom::Start(self.offset - n as u64))?;
            let mut probe = vec![0; n];
            file.read_exact(&mut probe)?;
            fresh = probe != self.raw[self.raw.len() - n..];
            if !fresh && size == self.offset {
                self.modified = modified;
                return Ok(());
            }
        }
        let start = size.saturating_sub(TAIL as u64);
        let append_from = if fresh { start } else { start.max(self.offset) };
        let mut bytes = vec![0; (size - append_from) as usize];
        file.seek(SeekFrom::Start(append_from))?;
        // A concurrent truncation should retain the last complete preview.
        file.read_exact(&mut bytes)?;
        if fresh {
            self.raw.clear();
        }
        let skip = (self.raw.len() + bytes.len()).saturating_sub(TAIL);
        self.raw.drain(..skip);
        self.raw.extend_from_slice(&bytes);
        self.modified = modified;
        self.offset = size;
        let preview = Preview::new(&self.raw, size);
        if fresh {
            if self.previews.len() == MAX_FILES {
                self.previews.pop_front();
            }
            self.selected = self.previews.len();
            self.previews.push_back(preview);
        } else {
            *self.previews.back_mut().unwrap() = preview;
        }
        Ok(())
    }

    pub fn show(&mut self, ui: &mut Ui, mut clipboard: Option<&mut Clipboard>) {
        if self.unavailable {
            ui.label(tr("foxy-log-unavailable"));
        }
        let n = self.previews.len();
        if n == 0 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if n > 1 {
                ui.add(Slider::new(&mut self.selected, 0..=n - 1).text(tr("foxy-log-history")));
            }
            if let Some(clipboard) = clipboard.as_mut()
                && ui.button(tr("foxy-log-copy")).clicked()
            {
                self.copy_failed = clipboard
                    .set_text(self.previews[self.selected].shown())
                    .is_err();
            }
            if self.copy_failed {
                ui.colored_label(egui::Color32::LIGHT_RED, tr("foxy-clipboard-error"));
            }
            if self.previews[self.selected].partial {
                ui.label(tr("foxy-log-tail"))
                    .on_hover_text(self.path.display().to_string());
            }
        });
        let preview = &self.previews[self.selected];
        let height = ui.text_style_height(&TextStyle::Monospace);
        ScrollArea::both()
            .id_salt((&self.path, self.selected))
            .auto_shrink([false; 2])
            .stick_to_bottom(true)
            .show_rows(ui, height, preview.rows.len() - 1, |ui, range| {
                for n in range {
                    ui.add(egui::Label::new(RichText::new(preview.line(n)).monospace()).extend());
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn repaint_is_throttled_and_an_incomplete_utf8_suffix_can_finish() {
        let root = tempdir().unwrap();
        let path = root.path().join("logger.txt");
        let mut log = LogView::default();
        let t = Instant::now();
        fs::write(&path, b"x\r\n\xd0").unwrap();
        log.poll(&path, t);
        assert_eq!(log.previews[0].shown(), "x\r\n�");
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"\x90\n")
            .unwrap();
        log.poll(&path, t + POLL / 2);
        assert_eq!(log.offset, 4);
        log.poll(&path, t + POLL);
        assert_eq!(log.previews.len(), 1);
        assert_eq!(log.previews[0].line(0), "x");
        assert_eq!(log.previews[0].line(1), "А");
    }

    #[test]
    fn huge_sparse_file_and_abnormal_lines_have_hard_bounds() {
        let root = tempdir().unwrap();
        let path = root.path().join("log");
        let mut f = File::create(&path).unwrap();
        f.seek(SeekFrom::Start(64 * 1024 * 1024)).unwrap();
        f.write_all(b"\nend").unwrap();
        let mut log = LogView::default();
        log.poll(&path, Instant::now());
        assert_eq!(log.raw.len(), TAIL);
        assert!(log.previews[0].partial);
        assert_eq!(log.previews[0].shown(), "end");
        let lines = Preview::new(&vec![b'\n'; TAIL], TAIL as u64);
        assert_eq!(lines.rows.len(), MAX_ROWS + 1);
        assert_eq!(lines.shown().len(), MAX_ROWS);
        let giant = Preview::new(&vec![0xff; TAIL], TAIL as u64);
        assert!(giant.rows.len() < MAX_ROWS);
        for n in 0..giant.rows.len() - 1 {
            assert!(giant.line(n).len() <= MAX_ROW_BYTES);
        }
        assert_eq!(giant.shown().len(), TAIL * 3);
    }

    #[test]
    fn replacement_with_identical_size_and_footer_replaces_the_view() {
        let root = tempdir().unwrap();
        let path = root.path().join("log");
        let mut log = LogView::default();
        for title in ["first", "other"] {
            fs::write(&path, format!("{title}\n{}", ".".repeat(OVERLAP))).unwrap();
            log.modified = None; // Emulate a filesystem without a reliable mtime.
            log.poll(
                &path,
                Instant::now()
                    + if title == "first" {
                        Duration::ZERO
                    } else {
                        POLL
                    },
            );
        }
        assert_eq!(log.previews.len(), 2);
        assert_eq!(log.previews[1].line(0), "other");
    }

    #[test]
    fn truncation_regrowth_and_missing_files_do_not_accumulate_old_runs() {
        let root = tempdir().unwrap();
        let path = root.path().join("log");
        let mut log = LogView::default();
        let t = Instant::now();
        for n in 0..20 {
            fs::write(&path, format!("{n}{}", "x".repeat(n as usize % 5))).unwrap();
            log.poll(&path, t + POLL * n);
            assert!(log.previews.len() <= MAX_FILES);
            assert_eq!(log.selected + 1, log.previews.len());
        }
        assert_eq!(log.previews.len(), MAX_FILES);
        assert_eq!(log.previews[0].shown(), "16x");
        fs::remove_file(&path).unwrap();
        log.poll(&path, t + POLL * 20);
        assert!(log.unavailable);
        assert_eq!(log.previews.back().unwrap().shown(), "19xxxx");
        let other = root.path().join("new");
        fs::write(&other, "new").unwrap();
        log.poll(&other, t + POLL * 20);
        assert_eq!(log.previews.len(), 1);
        assert_eq!(log.previews[0].shown(), "new");
    }
}
