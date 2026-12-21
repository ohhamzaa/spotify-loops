//! Right-to-left text (Arabic, Hebrew) for egui.
//!
//! egui shapes each run of text with ONE direction guessed from its first letter, so a title like
//! "ماذا بعد - Maza Ba3d" came out fully reversed ("d3aB azaM - …"). We run the Unicode bidi
//! algorithm ourselves and hand egui the pieces in visual (left→right) order; each piece is then a
//! single direction, which egui's shaper handles correctly (including Arabic letter joining).
use eframe::egui::text::{ByteIndex, LayoutJob, LayoutSection, TextFormat};
use unicode_bidi::BidiInfo;

pub fn has_rtl(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF))
}

/// `s` split into single-direction pieces, in the order they appear on screen (left to right).
/// Right-to-left runs are split into words (and the spaces between them) and reversed, so every
/// piece is one word that egui can shape on its own; Arabic joining happens inside a word.
pub fn visual_pieces(s: &str) -> Vec<String> {
    if !has_rtl(s) { return vec![s.to_owned()]; }
    let info = BidiInfo::new(s, None);
    let mut out = vec![];
    for para in &info.paragraphs {
        let (levels, runs) = info.visual_runs(para, para.range.clone());
        for run in runs {
            let piece = &s[run.clone()];
            if !levels[run.start].is_rtl() { out.push(piece.to_owned()); continue; }
            let mut words: Vec<String> = vec![];
            for c in piece.chars() {
                let space = c.is_whitespace();
                match words.last_mut() {
                    Some(w) if w.chars().next().is_some_and(|f| f.is_whitespace()) == space => w.push(c),
                    _ => words.push(c.to_string()),
                }
            }
            for w in words.into_iter().rev() {
                // a word with no RTL letters (like "|" or "(") is flipped here; brackets mirrored
                out.push(if has_rtl(&w) { w } else {
                    w.chars().rev().map(|c| match c { '(' => ')', ')' => '(', '[' => ']', ']' => '[', '<' => '>', '>' => '<', c => c }).collect()
                });
            }
        }
    }
    out
}

pub fn job(s: &str, fmt: TextFormat) -> LayoutJob {
    let mut job = LayoutJob::default();
    // Push sections directly: LayoutJob::append merges same-format neighbours back into one run.
    for piece in visual_pieces(s) {
        let start = job.text.len();
        job.text.push_str(&piece);
        job.sections.push(LayoutSection { leading_space: 0.0, wrap_indent: 0.0, byte_range: ByteIndex(start)..ByteIndex(job.text.len()), format: fmt.clone() });
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_title_keeps_latin_forward() {
        let v = visual_pieces("ماذا بعد - Maza Ba3d");
        let joined: String = v.concat();
        assert!(joined.contains("Maza Ba3d"), "{v:?}");
        assert!(joined.starts_with("Maza"), "latin part shows on the left in an RTL line: {v:?}");
    }
    #[test]
    fn pure_rtl_words_reversed() {
        assert_eq!(visual_pieces("ما تسألنيش | ريد").concat(), "ريد | تسألنيش ما");
    }
    #[test]
    fn plain_latin_untouched() { assert_eq!(visual_pieces("Karef"), vec!["Karef"]); }
}
