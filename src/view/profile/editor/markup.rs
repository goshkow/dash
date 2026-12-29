//! Read-only BBCode preview. The editor keeps the original text for saving.
use crate::profile::editor::exhibits::MAX_VALUE_BYTES as MAX_BYTES;
use gpui::{
    px, rgb, rgba, FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, UnderlineStyle,
};
use std::ops::Range;

const MAX_LINES: usize = 512;
const MAX_DEPTH: usize = 32;

#[derive(Default)]
pub(super) struct Line {
    pub text: String,
    pub heading: bool,
    pub quote: bool,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
}

enum Token<'a> {
    Text(&'a str),
    Open(String, &'a str),
    Close,
    Item,
}

// Keep opening tags literal until their matching close is found. Spoilers
// are redacted first, including unfinished ones and those in literal blocks.
fn tokens(input: &str) -> Vec<Token<'_>> {
    let mut result = Vec::new();
    let mut pending: Vec<(String, &str, usize)> = Vec::new();
    let mut hidden = 0usize;
    for piece in input.split_inclusive(']') {
        let Some((before, tag)) = piece.strip_suffix(']').and_then(|s| s.rsplit_once('[')) else {
            if hidden == 0 {
                result.push(Token::Text(piece));
            }
            continue;
        };
        if hidden == 0 && !before.is_empty() {
            result.push(Token::Text(before));
        }
        let raw = &piece[before.len()..];
        let (key, value) = tag.split_once('=').unwrap_or((tag, ""));
        let closing = key.starts_with('/');
        let name = key.strip_prefix('/').unwrap_or(key).to_ascii_lowercase();
        if name.trim() == "spoiler" && !closing {
            if hidden == 0 {
                result.push(Token::Text("[спойлер]"));
            }
            hidden += 1;
            continue;
        }
        if hidden > 0 {
            if tag.eq_ignore_ascii_case("/spoiler") {
                hidden -= 1;
            }
            continue;
        }
        if closing && key == tag && pending.last().is_some_and(|p| p.0 == name) {
            let (name, value, index) = pending.pop().unwrap();
            result[index] = Token::Open(name, value);
            result.push(Token::Close);
            continue;
        }
        let literal = pending
            .last()
            .is_some_and(|p| matches!(p.0.as_str(), "code" | "noparse"));
        if !literal && tag == "*" {
            result.push(Token::Item);
            continue;
        }
        let supported = match name.as_str() {
            "url" | "quote" => !value.contains(['\n', '\r']) && (key == tag || !value.is_empty()),
            "b" | "i" | "u" | "strike" | "h1" | "h2" | "h3" | "hr" | "code" | "noparse"
            | "list" | "olist" => key == tag,
            _ => false,
        };
        if !literal && !closing && supported && pending.len() < MAX_DEPTH {
            pending.push((name, value, result.len()));
        }
        result.push(Token::Text(raw));
    }
    result
}

#[derive(Clone, Copy, Default)]
struct Format {
    style: HighlightStyle,
    heading: bool,
    quote: bool,
}

#[derive(Default)]
struct Preview {
    lines: Vec<Line>,
    line: Line,
    after_block: bool,
    max_lines: usize,
}

impl Preview {
    fn block(&mut self) {
        if !self.line.text.is_empty() {
            self.lines.push(std::mem::take(&mut self.line));
        }
        self.after_block = true;
    }

    fn write(&mut self, text: &str, format: Format) {
        for part in text.split_inclusive('\n') {
            if self.lines.len() > self.max_lines {
                return;
            }
            let s = part.strip_suffix('\n').unwrap_or(part);
            if !s.is_empty() {
                self.after_block = false;
                let line = &mut self.line;
                line.heading = format.heading;
                line.quote = format.quote;
                let start = line.text.len();
                line.text.push_str(s);
                if format.style != HighlightStyle::default() {
                    match line.highlights.last_mut() {
                        Some((range, style)) if range.end == start && *style == format.style => {
                            range.end = line.text.len();
                        }
                        _ => line.highlights.push((start..line.text.len(), format.style)),
                    }
                }
            }
            if part.ends_with('\n') {
                if !self.after_block {
                    self.lines.push(std::mem::take(&mut self.line));
                }
                self.after_block = false;
            }
        }
    }
}

pub(super) fn parse(text: &str) -> Vec<Line> {
    parse_limited(text, MAX_LINES)
}

pub(super) fn summary(text: &str) -> Vec<Line> {
    grouped(text, crate::profile::community_edit::SUMMARY_LIMIT + 1)
}

pub(super) fn showcase(text: &str) -> Vec<Line> {
    // A showcase can contain more lines than the entire bio character budget.
    // Bound the number of GPUI elements after merging equally styled lines.
    let mut groups = grouped(text, MAX_BYTES);
    if groups.len() > MAX_LINES {
        groups.truncate(MAX_LINES - 1);
        groups.push(Line {
            text: "…".into(),
            ..Default::default()
        });
    }
    groups
}

// Keep multiline text in a few GPUI runs. Rebase byte offsets after joining
// lines, including any blank lines between them.
fn grouped(text: &str, max_lines: usize) -> Vec<Line> {
    if text.len() <= MAX_BYTES && !text.contains('[') {
        return vec![Line {
            text: if text.contains('\r') {
                text.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                text.to_owned()
            },
            ..Default::default()
        }];
    }
    let mut groups = Vec::<Line>::new();
    for line in parse_limited(text, max_lines) {
        if let Some(group) = groups
            .last_mut()
            .filter(|g| g.heading == line.heading && g.quote == line.quote)
        {
            group.text.push('\n');
            let start = group.text.len();
            group.text.push_str(&line.text);
            group.highlights.extend(
                line.highlights
                    .into_iter()
                    .map(|(r, style)| (r.start + start..r.end + start, style)),
            );
        } else {
            groups.push(line);
        }
    }
    groups
}

fn parse_limited(text: &str, max_lines: usize) -> Vec<Line> {
    let input = text[..text.floor_char_boundary(MAX_BYTES)]
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut out = Preview {
        max_lines,
        ..Default::default()
    };
    let mut format = Format::default();
    let mut stack = Vec::new();
    // Numbering belongs to a list, independent of inline formatting changes.
    let mut lists = Vec::new();
    for token in tokens(&input) {
        if out.lines.len() > max_lines {
            break;
        }
        match token {
            Token::Text(s) => out.write(s, format),
            Token::Item => {
                let Some(n) = lists.last_mut() else {
                    out.write("[*]", format);
                    continue;
                };
                if out.line.text.trim().is_empty() {
                    out.line = Line::default();
                }
                out.block();
                if *n == 0 {
                    out.write("• ", format);
                } else {
                    out.write(&format!("{n}. "), format);
                    *n += 1;
                }
            }
            Token::Open(name, value) => {
                let block = matches!(
                    name.as_str(),
                    "h1" | "h2" | "h3" | "hr" | "quote" | "list" | "olist" | "code"
                );
                stack.push((format, block, matches!(name.as_str(), "list" | "olist")));
                if block {
                    out.block();
                }
                match name.as_str() {
                    "b" => format.style.font_weight = Some(FontWeight::BOLD),
                    "i" => format.style.font_style = Some(FontStyle::Italic),
                    "strike" => {
                        format.style.strikethrough = Some(StrikethroughStyle {
                            thickness: px(1.),
                            ..Default::default()
                        })
                    }
                    "url" | "u" => {
                        if name == "url" {
                            format.style.color = Some(rgb(0x67c1f5).into());
                        }
                        format.style.underline = Some(UnderlineStyle {
                            thickness: px(1.),
                            ..Default::default()
                        });
                    }
                    "h1" | "h2" | "h3" => format.heading = true,
                    "quote" => {
                        format.quote = true;
                        if !value.is_empty() {
                            out.write(value, format);
                            out.block();
                        }
                    }
                    "list" => lists.push(0),
                    "olist" => lists.push(1),
                    "code" => format.style.background_color = Some(rgba(0xffffff15).into()),
                    "hr" => out.write("────────────", format),
                    _ => {}
                }
            }
            Token::Close => {
                let (prior, block, list) = stack.pop().unwrap();
                if list {
                    lists.pop();
                    if out.line.text.trim().is_empty() {
                        out.line = Line::default();
                    }
                }
                if block {
                    out.block();
                }
                format = prior;
            }
        }
    }
    out.block();
    if text.len() > MAX_BYTES || out.lines.len() > max_lines {
        out.lines.truncate(max_lines - 1);
        out.lines.push(Line {
            text: "…".into(),
            ..Line::default()
        });
    }
    out.lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_runs_are_disjoint_utf8_ranges() {
        let lines = parse("🙂[B]я[i]漢[/i]я[/b]\r\n[u]а[/u] [strike]б[/strike]");
        assert_eq!(lines[0].text, "🙂я漢я");
        let runs = &lines[0].highlights;
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].0, 4..6);
        assert_eq!(runs[1].0, 6..9);
        assert_eq!(runs[2].0, 9..11);
        assert!(runs
            .iter()
            .all(|(_, s)| s.font_weight == Some(FontWeight::BOLD)));
        assert_eq!(runs[1].1.font_style, Some(FontStyle::Italic));
        assert_eq!(runs[2].1.font_style, None);
        assert!(lines[1].highlights[0].1.underline.is_some());
        assert!(lines[1].highlights[1].1.strikethrough.is_some());
    }

    #[test]
    fn blocks_and_explicit_breaks() {
        let lines = parse("[h2]Имя[/h2]\n\n[quote=Автор]Привет[/quote][list]\n  [*]A[*]B\n  [/list][olist][b][*]C[/b][*]D[/olist]");
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            ["Имя", "", "Автор", "Привет", "• A", "• B", "1. C", "2. D"]
        );
        assert!(lines[0].heading && lines[2].quote && lines[3].quote && !lines[4].quote);
    }

    #[test]
    fn links_are_only_styled_text_and_spoilers_stay_hidden() {
        let lines = parse("[url=javascript:x]сайт[/url] [url]abc[/url][spoiler][spoiler]1[/spoiler]2[/SPOILER]![spoiler]3");
        assert_eq!(lines[0].text, "сайт abc[спойлер]![спойлер]");
        assert_eq!(lines[0].highlights.len(), 2);
        assert!(lines[0].highlights[0].1.color.is_some());
    }

    #[test]
    fn preserve_literals_and_ignore_unknown_or_incomplete_tags() {
        let lines = parse("[code]\t[b]x[/b]\n  [spoiler]x[/spoiler][/code][noparse][u]y[/u][/noparse] [10/10] [*] [b]z");
        assert_eq!(lines[0].text, "\t[b]x[/b]");
        assert_eq!(lines[0].highlights.len(), 1);
        assert_eq!(lines[1].text, "  [спойлер]");
        assert_eq!(lines[2].text, "[u]y[/u] [10/10] [*] [b]z");
        assert!(lines[2].highlights.is_empty());
    }

    #[test]
    fn summary_keeps_long_multiline_text_and_rebases_utf8_highlights() {
        let prefix = "🙂\n\n".repeat(700);
        let text = format!("{prefix}[b]Финал[/b]\r\n[spoiler]не видно[/spoiler]");
        let groups = summary(&text);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].text, format!("{prefix}Финал\n[спойлер]"));
        assert_eq!(&groups[0].text[groups[0].highlights[0].0.clone()], "Финал");
        let plain = "д\n".repeat(3999) + "Я!";
        assert_eq!(summary(&plain)[0].text, plain);
        assert_eq!(summary("А\r\n\r\nБ\r")[0].text, "А\n\nБ\n");
        let blocks = summary("[h1]Имя[/h1]\n[quote]Цитата[/quote]Текст");
        assert!(blocks[0].heading && blocks[1].quote && !blocks[2].quote);
    }

    #[test]
    fn showcase_preserves_the_tail_beyond_bio_limits_and_bounds_styled_blocks() {
        let prefix = "я\n".repeat(9000);
        let input = format!("{prefix}[spoiler]секрет[/spoiler][b]Финал[/b]");
        let groups = showcase(&input);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].text, format!("{prefix}[спойлер]Финал"));
        assert_eq!(&groups[0].text[groups[0].highlights[0].0.clone()], "Финал");
        let many = showcase(&"[h1]A[/h1]Б".repeat(MAX_LINES));
        assert_eq!(many.len(), MAX_LINES);
        assert_eq!(many.last().unwrap().text, "…");
    }

    #[test]
    fn bounded_on_large_and_deep_input() {
        let huge = parse(&"漢".repeat(MAX_BYTES));
        assert!(huge[0].text.len() <= MAX_BYTES);
        assert_eq!(huge[1].text, "…");
        assert_eq!(parse(&"x\n".repeat(MAX_LINES))[MAX_LINES - 1].text, "x");
        assert_eq!(parse(&"x\n".repeat(1000)).len(), MAX_LINES);
        let nested = format!(
            "{}[spoiler]секрет[/spoiler]{}",
            "[b]".repeat(80),
            "[/b]".repeat(80)
        );
        assert!(!parse(&nested)[0].text.contains("секрет"));
    }
}
