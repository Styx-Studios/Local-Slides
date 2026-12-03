//! Markdown outlines (`.md` files, and the AI chat's answers): each heading starts a slide, list
//! items become nested bullets, and inline `**bold**`, `*italic*` and `` `code` `` become run
//! properties instead of staying as literal marks.

use localslides_model::Presentation;
use localslides_model::text::{Run, RunProps};

use crate::{OutlineSlides, add_outline_slides, outline_to_slides};

/// An ATX heading's text (CommonMark: up to three spaces, one to six `#`, then a space or the end;
/// a closing run of `#` is dropped).
pub(crate) fn md_heading(line: &str) -> Option<&str> {
    let t = line.strip_prefix("   ").or_else(|| line.strip_prefix("  ")).or_else(|| line.strip_prefix(' ')).unwrap_or(line);
    let hashes = t.chars().take_while(|c| *c == '#').count();
    let rest = t.get(hashes..)?;
    if !(1..=6).contains(&hashes) || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let rest = rest.trim();
    let closed = rest.trim_end_matches('#');
    Some(if closed.is_empty() || closed.ends_with([' ', '\t']) { closed.trim_end() } else { rest })
}

/// A list item's nesting level (two spaces or a tab each) and text: `-`, `*` or `+`, or digits
/// then `.` or `)`, followed by a space.
pub(crate) fn md_list_item(line: &str) -> Option<(u8, &str)> {
    let indent: usize = line.chars().take_while(|c| matches!(c, ' ' | '\t')).map(|c| if c == '\t' { 2 } else { 1 }).sum();
    let t = line.trim_start();
    let rest = match t.strip_prefix(['-', '*', '+']) {
        Some(r) => r,
        None => {
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            if digits == 0 || digits > 9 {
                return None;
            }
            t.get(digits..)?.strip_prefix(['.', ')'])?
        }
    };
    rest.starts_with([' ', '\t']).then(|| ((indent / 2).min(8) as u8, rest.trim()))
}

/// A thematic break (`---`, `***`, `___`, spaces allowed): a divider, not slide text.
fn md_break(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && ["-", "*", "_"].iter().any(|mark| t.chars().all(|c| c.to_string() == *mark))
}

/// How many slides [`markdown_to_slides`] makes of `text` from headings (0: it has none, and is
/// read as a plain outline).
pub fn markdown_slide_count(text: &str) -> usize {
    text.lines().filter(|line| md_heading(line).is_some()).count()
}

/// Markdown outline text (`.md`): each heading starts a slide with its text as the title; list
/// items under it become bullets nested by their indentation, other lines body paragraphs. Text
/// before the first heading is skipped, as indented lines before the first title are in the
/// plain format. Bold, italic and code spans become run properties. A file without headings is
/// read as a plain outline ([`outline_to_slides`]).
pub fn markdown_to_slides(p: &mut Presentation, text: &str) -> usize {
    if markdown_slide_count(text) == 0 {
        return outline_to_slides(p, text);
    }
    let mut slides: OutlineSlides = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || md_break(line) {
            continue;
        }
        if let Some(title) = md_heading(line) {
            slides.push((inline_runs(title), Vec::new()));
        } else if let Some((_, body)) = slides.last_mut() {
            let (level, text) = md_list_item(line).unwrap_or((0, line.trim()));
            body.push((level, inline_runs(text)));
        }
    }
    add_outline_slides(p, slides)
}

/// The emphasis a delimiter run of `len` marks stands for: 1 italic, 2 bold, 3 both.
#[derive(Clone, Copy, PartialEq)]
struct Emphasis {
    bold: bool,
    italic: bool,
}

impl Emphasis {
    fn of(len: usize) -> Self {
        Emphasis { bold: len >= 2, italic: len != 2 }
    }
}

/// The text of one line as runs: `**bold**` / `__bold__`, `*italic*` / `_italic_`, `***both***`,
/// `` `code` `` (kept as plain text) and `\`-escaped punctuation. A mark with no partner later in
/// the line is ordinary text, and `_` inside a word (`snake_case`) is never emphasis.
pub(crate) fn inline_runs(text: &str) -> Vec<Run> {
    let chars: Vec<char> = text.chars().collect();
    let mut runs = Vec::new();
    let mut buf = String::new();
    let mut on = Emphasis { bold: false, italic: false };
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c == '\\' && chars.get(i + 1).is_some_and(char::is_ascii_punctuation) {
            buf.extend(chars.get(i + 1));
            i += 2;
            continue;
        }
        if c == '`'
            && let Some(end) = chars.iter().skip(i + 1).position(|n| *n == '`').map(|k| i + 1 + k)
        {
            buf.extend(chars.get(i + 1..end).unwrap_or_default());
            i = end + 1;
            continue;
        }
        if c != '*' && c != '_' {
            buf.push(c);
            i += 1;
            continue;
        }
        let len = chars.iter().skip(i).take_while(|n| **n == c).count();
        let before = i.checked_sub(1).and_then(|k| chars.get(k)).copied();
        let after = chars.get(i + len).copied();
        let mark = Emphasis::of(len);
        // What this run would close is all on; what it would open is all off.
        let all_on = (!mark.bold || on.bold) && (!mark.italic || on.italic);
        let any_on = (mark.bold && on.bold) || (mark.italic && on.italic);
        let word = |ch: Option<char>| ch.is_some_and(char::is_alphanumeric);
        let closes = len <= 3 && all_on && before.is_some_and(|b| !b.is_whitespace()) && (c == '*' || !word(after));
        let opens = len <= 3
            && !any_on
            && after.is_some_and(|a| !a.is_whitespace())
            && (c == '*' || !word(before))
            && has_closer(&chars, i + len, c, len);
        if closes || opens {
            flush(&mut runs, &mut buf, on);
            if mark.bold {
                on.bold = opens;
            }
            if mark.italic {
                on.italic = opens;
            }
        } else {
            buf.extend(std::iter::repeat_n(c, len));
        }
        i += len;
    }
    flush(&mut runs, &mut buf, on);
    runs
}

/// Whether a run of exactly `len` `mark`s that can close (after a non-space) follows `from`.
fn has_closer(chars: &[char], from: usize, mark: char, len: usize) -> bool {
    let mut i = from;
    while let Some(&c) = chars.get(i) {
        if c != mark {
            i += 1;
            continue;
        }
        let n = chars.iter().skip(i).take_while(|x| **x == mark).count();
        let before = i.checked_sub(1).and_then(|k| chars.get(k));
        if n == len && before.is_some_and(|b| !b.is_whitespace()) && i > from {
            return true;
        }
        i += n;
    }
    false
}

/// Moves the text gathered so far into a run with the emphasis in force.
fn flush(runs: &mut Vec<Run>, buf: &mut String, on: Emphasis) {
    if buf.is_empty() {
        return;
    }
    let props = RunProps { bold: on.bold.then_some(true), italic: on.italic.then_some(true), ..Default::default() };
    runs.push(Run::with(std::mem::take(buf), props));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each run's text and whether it is bold and italic.
    fn shape(runs: &[Run]) -> Vec<(&str, bool, bool)> {
        runs.iter().map(|r| (r.text.as_str(), r.props.bold == Some(true), r.props.italic == Some(true))).collect()
    }

    #[test]
    fn bold_and_italic_become_run_properties() {
        assert_eq!(shape(&inline_runs("Light becomes **sugar**")), [("Light becomes ", false, false), ("sugar", true, false)]);
        assert_eq!(shape(&inline_runs("a *b* c")), [("a ", false, false), ("b", false, true), (" c", false, false)]);
        assert_eq!(shape(&inline_runs("__x__ and _y_")), [("x", true, false), (" and ", false, false), ("y", false, true)]);
        assert_eq!(shape(&inline_runs("***both*** done")), [("both", true, true), (" done", false, false)]);
        assert_eq!(shape(&inline_runs("**bold *and italic* inside**")), [
            ("bold ", true, false),
            ("and italic", true, true),
            (" inside", true, false)
        ]);
    }

    #[test]
    fn marks_without_a_partner_stay_text() {
        assert_eq!(shape(&inline_runs("2 * 3 = 6")), [("2 * 3 = 6", false, false)]);
        assert_eq!(shape(&inline_runs("**open only")), [("**open only", false, false)]);
        assert_eq!(shape(&inline_runs("snake_case_name")), [("snake_case_name", false, false)]);
        assert_eq!(shape(&inline_runs(r"\*not italic\*")), [("*not italic*", false, false)]);
        assert_eq!(shape(&inline_runs("run `cargo **x**` now")), [("run cargo **x** now", false, false)]);
    }

    #[test]
    fn breaks_are_dividers_not_text() {
        assert!(md_break("---") && md_break(" * * * ") && md_break("___"));
        assert!(!md_break("--") && !md_break("- item"));
    }

    #[test]
    fn a_heading_outline_makes_formatted_slides() {
        let mut p = localslides_model::defaults::new_presentation(None);
        p.slides.clear();
        let md = "Intro remark\n# **Big** idea\n- one *two*\n---\n## Next\n1. three\n";
        assert_eq!(markdown_slide_count(md), 2);
        assert_eq!(markdown_to_slides(&mut p, md), 2);
        let title = p.slides[0].shapes[0].text.as_ref().map(|t| t.paragraphs[0].runs.clone()).unwrap_or_default();
        assert_eq!(shape(&title), [("Big", true, false), (" idea", false, false)]);
        let body = p.slides[0].shapes[1].text.as_ref().map(|t| t.paragraphs.len()).unwrap_or_default();
        assert_eq!(body, 1, "the divider is not a bullet");
    }
}
