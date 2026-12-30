//! Release notes of an update: the small Markdown subset that `scripts/release-notes.ps1` and
//! GitHub produce (headings, bullet lists, bold, inline code and links). Images and HTML are not
//! rendered.

use std::ops::Range;

use gpui_kit::{AnyElement, FontWeight, HighlightStyle, IntoElement, ParentElement, Styled, StyledText, div, px};

use crate::theme::Palette;

/// One line of text with the byte ranges that are bold.
#[derive(Debug, Default, PartialEq)]
pub struct Line {
    pub text: String,
    pub bold: Vec<Range<usize>>,
}

#[derive(Debug, PartialEq)]
pub enum Block {
    Heading(Line),
    Bullet(Line),
    Paragraph(Line),
}

/// Splits the notes into blocks. The "Full Changelog" compare link and HTML comments are dropped
/// (the page has its own link to the release).
pub fn parse(notes: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut in_comment = false;
    for raw in notes.lines() {
        let line = raw.trim();
        if in_comment || line.starts_with("<!--") {
            in_comment = !line.contains("-->");
            continue;
        }
        if line.is_empty() || line.trim_start_matches('*').starts_with("Full Changelog") {
            continue;
        }
        let heading = line.trim_start_matches('#');
        if heading.len() < line.len() && heading.starts_with(' ') {
            blocks.push(Block::Heading(inline(heading.trim())));
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            blocks.push(Block::Bullet(inline(item.trim())));
        } else {
            blocks.push(Block::Paragraph(inline(line)));
        }
    }
    blocks
}

/// Resolves `**bold**`, `` `code` `` and `[label](url)` into plain text plus bold ranges.
fn inline(source: &str) -> Line {
    let mut line = Line::default();
    let mut bold_from = None;
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("**") {
            match bold_from.take() {
                Some(start) => line.bold.push(start..line.text.len()),
                None => bold_from = Some(line.text.len()),
            }
            rest = after;
        } else if c == '`' {
            rest = &rest[1..];
        } else if let Some((label, after)) = link(rest) {
            line.text.push_str(label);
            rest = after;
        } else {
            line.text.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    line
}

/// `[label](url)` at the start of `s`: the label and what follows.
fn link(s: &str) -> Option<(&str, &str)> {
    let (label, tail) = s.strip_prefix('[')?.split_once("](")?;
    let (_, after) = tail.split_once(')')?;
    (!label.contains('[')).then_some((label, after))
}

fn styled(line: Line) -> StyledText {
    let bold = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    StyledText::new(line.text).with_highlights(line.bold.into_iter().map(|r| (r, bold)))
}

/// One element per block.
pub fn elements(blocks: Vec<Block>, c: &Palette) -> Vec<AnyElement> {
    blocks
        .into_iter()
        .map(|block| match block {
            Block::Heading(line) => {
                div().pt(px(4.)).font_weight(FontWeight::SEMIBOLD).child(styled(line)).into_any_element()
            }
            Block::Bullet(line) => div()
                .flex()
                .items_start()
                .gap(px(8.))
                .text_color(c.muted)
                .child(div().flex_none().child("•"))
                .child(div().flex_1().min_w_0().child(styled(line)))
                .into_any_element(),
            Block::Paragraph(line) => div().text_color(c.muted).child(styled(line)).into_any_element(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        Line { text: text.to_owned(), bold: Vec::new() }
    }

    #[test]
    fn parses_headings_bullets_and_inline_markup() {
        let notes = "### New\r\n- Download **Java** from `Temurin` ([docs](https://x.y))\n* second\n\nPlain #1";
        assert_eq!(
            parse(notes),
            vec![
                Block::Heading(line("New")),
                Block::Bullet(Line {
                    text: "Download Java from Temurin (docs)".to_owned(),
                    bold: std::iter::once(9..13).collect()
                }),
                Block::Bullet(line("second")),
                Block::Paragraph(line("Plain #1")),
            ]
        );
    }

    #[test]
    fn notes_with_only_the_compare_link_are_empty() {
        let notes =
            "<!-- Release notes generated\nby GitHub -->\n**Full Changelog**: https://github.com/a/b/compare/v1...v2";
        assert!(parse(notes).is_empty());
    }

    #[test]
    fn unbalanced_markup_keeps_the_text() {
        assert_eq!(parse("a ** b [c] d"), vec![Block::Paragraph(line("a  b [c] d"))]);
    }
}
