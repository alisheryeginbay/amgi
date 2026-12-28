//! Turning Anki note content into amgi Markdown: template rendering, HTML to
//! inline Markdown, and `{{c1::cloze}}` to `[cloze]`.

use std::collections::{BTreeSet, HashMap};

/// Render an Anki card template. Supports `{{Field}}`, `{{filter:Field}}`,
/// `{{#Field}}…{{/Field}}` and `{{^Field}}…{{/Field}}`. Unknown fields render empty.
pub fn render_template(template: &str, fields: &HashMap<&str, &str>) -> String {
    let mut out = String::new();
    // Each open section records whether its content is shown.
    let mut sections: Vec<bool> = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let visible = sections.iter().all(|&shown| shown);
        if visible {
            out.push_str(&rest[..start]);
        }
        let Some(len) = rest[start + 2..].find("}}") else {
            rest = &rest[start..];
            break;
        };
        let tag = rest[start + 2..start + 2 + len].trim();
        rest = &rest[start + 2 + len + 2..];

        let non_empty = |name: &str| fields.get(name.trim()).is_some_and(|v| !is_blank(v));
        if let Some(name) = tag.strip_prefix('#') {
            sections.push(non_empty(name));
        } else if let Some(name) = tag.strip_prefix('^') {
            sections.push(!non_empty(name));
        } else if tag.starts_with('/') {
            sections.pop();
        } else if visible {
            out.push_str(&field_reference(tag, fields));
        }
    }
    if sections.iter().all(|&shown| shown) {
        out.push_str(rest);
    }
    out
}

/// An answer template with each typing box (`{{type:Back}}`, `{{type:nc:Back}}`)
/// replaced by its field: on the answer side Anki shows the correct answer there,
/// and it is often the only place the template shows it.
pub fn answer_template(template: &str) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start + 2..].find("}}") else { break };
        let tag = rest[start + 2..start + 2 + len].trim();
        out.push_str(&rest[..start]);
        match tag.strip_prefix("type:") {
            Some(field) => {
                let field = field.strip_prefix("nc:").unwrap_or(field);
                out.push_str(&format!("{{{{{field}}}}}"));
            }
            None => out.push_str(&rest[start..start + 2 + len + 2]),
        }
        rest = &rest[start + 2 + len + 2..];
    }
    out.push_str(rest);
    out
}

/// `Field` or `filter:filter:Field`.
fn field_reference(tag: &str, fields: &HashMap<&str, &str>) -> String {
    let mut parts = tag.rsplit(':');
    let name = parts.next().unwrap_or_default().trim();
    let value = fields.get(name).copied().unwrap_or_default();
    let mut value = value.to_string();
    // Filters apply right to left, innermost first.
    for filter in parts {
        let filter = filter.trim();
        value = match filter {
            "text" => strip_html(&value),
            // Typing boxes and text-to-speech have no Markdown equivalent.
            "cloze-only" => String::new(),
            f if f.starts_with("tts") || f.starts_with("type") => String::new(),
            "kanji" => strip_ruby(&value, false),
            "kana" => strip_ruby(&value, true),
            _ => value,
        };
    }
    value
}

/// Anki ruby syntax `日本[にほん] 語[ご]`: keep either the base text or the reading.
/// A space before a base only separates it and is dropped.
fn strip_ruby(s: &str, reading: bool) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find(']').map(|c| c + open) else { break };
        let (prefix, base) = match rest[..open].rfind(' ') {
            Some(space) => (&rest[..space], &rest[space + 1..open]),
            None => ("", &rest[..open]),
        };
        out.push_str(prefix);
        out.push_str(if reading { &rest[open + 1..close] } else { base });
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

fn is_blank(html: &str) -> bool {
    strip_html(html).trim().is_empty()
}

/// Plain text with tags removed and entities decoded.
pub fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&decode_entities(&rest[..lt]));
        match rest[lt..].find('>') {
            Some(gt) => rest = &rest[lt + gt + 1..],
            None => {
                rest = &rest[lt..];
                break;
            }
        }
    }
    out.push_str(&decode_entities(rest));
    out
}

/// Media referenced while converting.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Media {
    /// How a link to a file in the media folder starts, such as `@/media/`.
    pub prefix: String,
    /// Anki media file names used by images.
    pub images: BTreeSet<String>,
    /// Anki media file names used by `[sound:…]` references.
    pub sounds: BTreeSet<String>,
}

/// Stands in for `[sound:…]` between finding sounds and reading tags.
const SOUND_TAG: &str = "amgi-sound";
/// Stands in for MathJax `\(…\)` and `\[…\]` between finding math and reading tags.
const MATH_TAG: &str = "amgi-math";
/// Open and close a quote, each on a line of its own until `tidy` turns them into `>`
/// at the start of the lines between.
const QUOTE_OPEN: char = '\u{E011}';
const QUOTE_CLOSE: char = '\u{E012}';
/// Indent the lines after this one, which continue a list item, until `INDENT_CLOSE`.
const INDENT_OPEN: char = '\u{E013}';
const INDENT_CLOSE: char = '\u{E014}';
/// A `<details>` with no `<summary>` first, titled as a browser titles it.
const NO_SUMMARY: char = '\u{E015}';

/// Convert Anki field HTML to inline Markdown on as few lines as needed. Text is
/// escaped so it renders literally, including `[` and `]` (cloze markup in amgi).
/// `<blockquote>` becomes a quote and `<details>` a folded one, `> [!note]- Summary`.
/// A list item's lines after its first are indented under it, and bold set by a
/// `<span>`'s style, as in Yomitan's sense numbers, is bold too.
/// Cloze markers `{{c1::…}}` pass through unchanged. Images and sounds link into the
/// media folder, both as `![](path)`; the app tells them apart by extension.
pub fn html_to_markdown(html: &str, media: &mut Media) -> String {
    let html = mark_math(&mark_sounds(html));
    let mut out = String::new();
    let mut in_code = false;
    // Open `<details>` and `<blockquote>` elements.
    let mut quotes = 0;
    // Where a `<details>`'s summary would go, until something else comes first.
    let mut summary_at: Option<usize> = None;
    // Open `<li>` elements, and whether each open `<span>` is bold.
    let mut items = 0;
    let mut spans: Vec<bool> = Vec::new();
    // Raw-text elements whose content is never shown.
    let mut skip_until: Option<&str> = None;
    let mut rest = html.as_str();

    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            if skip_until.is_none() {
                push_text(&mut out, rest, in_code);
            }
            break;
        };
        if skip_until.is_none() {
            push_text(&mut out, &rest[..lt], in_code);
        }
        rest = &rest[lt..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let Some(gt) = rest.find('>') else {
            // A lone `<` is text.
            if skip_until.is_none() {
                push_text(&mut out, rest, in_code);
            }
            break;
        };
        let tag = &rest[1..gt];
        rest = &rest[gt + 1..];

        let closing = tag.starts_with('/');
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if let Some(until) = skip_until {
            if closing && name == until {
                skip_until = None;
            }
            continue;
        }
        match name.as_str() {
            "script" | "style" if !closing => {
                skip_until = Some(if name == "script" { "script" } else { "style" })
            }
            // Cards have no ruby, so a reading follows its text in brackets; `<rp>`
            // holds fallback brackets of its own.
            "rp" if !closing => skip_until = Some("rp"),
            // Yomitan's caption for a dictionary image, which a card shows itself.
            "span" if !closing && attribute(tag, "class").is_some_and(|c| c.split_whitespace().any(|c| c == "gloss-image-link-text")) => {
                skip_until = Some("span")
            }
            "details" | "blockquote" if !closing => {
                quotes += 1;
                // A list item that starts with one has no line of its own: the quote is
                // indented in its place.
                drop_bullet(&mut out);
                out.push('\n');
                out.push(QUOTE_OPEN);
                if name == "details" {
                    out.push_str(if has_attribute(tag, "open") { "[!note]+" } else { "[!note]-" });
                    summary_at = Some(out.len());
                    out.push(NO_SUMMARY);
                }
                out.push('\n');
            }
            "details" | "blockquote" if quotes > 0 => {
                quotes -= 1;
                out.push('\n');
                out.push(QUOTE_CLOSE);
                out.push('\n');
            }
            // The first thing in a `<details>` names it; a summary anywhere else is a line.
            "summary" if !closing => match summary_at.take() {
                Some(at) if out[at..].trim_matches(|c: char| c.is_whitespace() || c == NO_SUMMARY).is_empty() => {
                    out.truncate(at);
                    out.push(' ');
                }
                _ => out.push('\n'),
            },
            "summary" => out.push('\n'),
            "rt" => out.push(if closing { '）' } else { '（' }),
            "br" | "hr" => out.push('\n'),
            // A list item's first block stays on its bullet's line.
            "div" | "p" | "tr" | "ul" | "ol" | "table" | "blockquote" | "h1" | "h2" | "h3"
            | "h4" | "h5" | "h6" => {
                if !at_bullet(&out) {
                    out.push('\n');
                }
            }
            "li" if !closing => {
                items += 1;
                drop_bullet(&mut out);
                out.push_str("\n- ");
                out.push(INDENT_OPEN);
            }
            "li" if items > 0 => {
                items -= 1;
                out.push(INDENT_CLOSE);
                out.push('\n');
            }
            "span" if !closing => {
                let bold = attribute(tag, "style").is_some_and(|style| bold_style(&style));
                if bold {
                    out.push_str("**");
                }
                spans.push(bold);
            }
            "span" => {
                if spans.pop() == Some(true) {
                    close_bold(&mut out);
                }
            }
            "td" | "th" if !closing => out.push(' '),
            "b" | "strong" if !closing => out.push_str("**"),
            "b" | "strong" => close_bold(&mut out),
            "i" | "em" => out.push('*'),
            "code" | "kbd" => {
                out.push('`');
                in_code = !closing;
            }
            "img" => {
                if let Some(image) = attribute(tag, "src").and_then(|src| media_markdown(&src, &mut media.images, &media.prefix)) {
                    out.push_str(&image);
                }
            }
            MATH_TAG => {
                if let Some(tex) = attribute(tag, "tex") {
                    out.push_str(&math_markdown(&clean_tex(&tex), attribute(tag, "display").as_deref() == Some("1")));
                }
            }
            SOUND_TAG => {
                // Sounds are always files in the package.
                let sound = attribute(tag, "src")
                    .filter(|src| !src.contains("://"))
                    .and_then(|src| media_markdown(&src, &mut media.sounds, &media.prefix));
                if let Some(sound) = sound {
                    out.push_str(&sound);
                }
            }
            _ => {}
        }
    }
    tidy(&out)
}

/// Whether `out` ends at a list item's bullet, with nothing after it yet.
fn at_bullet(out: &str) -> bool {
    let line = out.rsplit('\n').next().unwrap_or_default();
    line.trim_end_matches(|c: char| c.is_whitespace() || c == INDENT_OPEN) == "-"
}

/// Take back a bullet nothing has followed yet, keeping the list item's indent.
fn drop_bullet(out: &mut String) {
    if at_bullet(out) {
        let start = out.rfind('\n').map_or(0, |i| i + 1);
        let indents = out[start..].matches(INDENT_OPEN).count();
        out.truncate(start);
        out.extend(std::iter::repeat_n(INDENT_OPEN, indents));
    }
}

/// Close bold after any space it ends with, as `**1.** run` rather than `**1. **run`,
/// which Markdown doesn't read as bold; bold around nothing is dropped.
fn close_bold(out: &mut String) {
    let text = out.trim_end_matches([' ', '\n']);
    let spaces = out[text.len()..].to_string();
    out.truncate(text.len());
    if out.ends_with("**") && !out.ends_with("\\**") {
        out.truncate(out.len() - 2);
    } else {
        out.push_str("**");
    }
    out.push_str(&spaces);
}

/// Whether a `style` attribute sets bold: `font-weight: bold`, `bolder`, or 600 up.
fn bold_style(style: &str) -> bool {
    style.split(';').any(|rule| {
        let Some((name, value)) = rule.split_once(':') else { return false };
        let value = value.trim().to_ascii_lowercase();
        name.trim().eq_ignore_ascii_case("font-weight")
            && (value == "bold" || value == "bolder" || value.parse::<u32>().is_ok_and(|w| w >= 600))
    })
}

/// Whether an HTML tag has the attribute `name`, with a value or without, as `open` in
/// `<details open>`.
fn has_attribute(tag: &str, name: &str) -> bool {
    tag.split(|c: char| c.is_whitespace() || c == '/').skip(1).any(|part| {
        let key = part.split('=').next().unwrap_or_default();
        key.eq_ignore_ascii_case(name)
    })
}

/// Value of an HTML attribute, quoted or not, with entities decoded.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name).map(|i| i + from) {
        from = i + name.len();
        // Must be a whole attribute name followed by `=`.
        let before_ok = lower[..i].ends_with(|c: char| c.is_whitespace());
        let Some(rest) = lower[from..].trim_start().strip_prefix('=') else { continue };
        if !before_ok {
            continue;
        }
        let value_start = tag.len() - rest.trim_start().len();
        let value = &tag[value_start..];
        let raw = match value.chars().next()? {
            q @ ('"' | '\'') => &value[1..value[1..].find(q)? + 1],
            // `<img src=a.png/>`: the slash closes the tag.
            _ => value.split(char::is_whitespace).next()?.trim_end_matches('/'),
        };
        return Some(decode_entities(raw));
    }
    None
}

/// `![](media/name.png)` for a file in the package, recorded in `used`. Remote
/// files are linked as they are.
fn media_markdown(src: &str, used: &mut BTreeSet<String>, prefix: &str) -> Option<String> {
    // Angle brackets and newlines cannot be written in a Markdown link.
    if src.contains(['<', '>', '\n']) {
        return None;
    }
    let path = if src.contains("://") {
        src.to_string()
    } else {
        // Anki media is a flat folder; anything else could escape the collection.
        if src.is_empty() || src.starts_with('.') || src.contains(['/', '\\']) {
            return None;
        }
        used.insert(src.to_string());
        format!("{prefix}{src}")
    };
    Some(if path.contains([' ', '(', ')']) { format!("![](<{path}>)") } else { format!("![]({path})") })
}

/// Replace MathJax `\(…\)` and `\[…\]` with a tag holding the TeX, so it is written
/// as `$…$` or `$$…$$` without the escaping text gets.
fn mark_math(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    loop {
        let open = [("\\(", "\\)", false), ("\\[", "\\]", true)]
            .into_iter()
            .filter_map(|(open, close, display)| rest.find(open).map(|i| (i, close, display)))
            .min_by_key(|(i, ..)| *i);
        let Some((start, close, display)) = open else { break };
        let Some(len) = rest[start + 2..].find(close) else { break };
        out.push_str(&rest[..start]);
        let tex = attribute_escape(&rest[start + 2..start + 2 + len]);
        out.push_str(&format!(r#"<{MATH_TAG} display="{}" tex="{tex}">"#, u8::from(display)));
        rest = &rest[start + 2 + len + 2..];
    }
    out.push_str(rest);
    out
}

fn attribute_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// TeX as typed in Anki's editor: drop any HTML and entities, on one line.
fn clean_tex(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        text.push_str(&rest[..lt]);
        text.push(' ');
        rest = rest[lt..].find('>').map_or("", |gt| &rest[lt + gt + 1..]);
    }
    text.push_str(rest);
    decode_entities(&text).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `$tex$`, or `$$tex$$` for display math. A cloze inside the math is taken out of it,
/// holding math of its own, as amgi's brackets are literal inside math:
/// `\(a = {{c1::b}}\)` becomes `$a =$ {{c1::$b$}}`.
fn math_markdown(tex: &str, display: bool) -> String {
    let delimiter = if display { "$$" } else { "$" };
    let wrap = |t: &str| {
        let t = t.trim();
        if t.is_empty() { String::new() } else { format!("{delimiter}{t}{delimiter}") }
    };
    let mut pieces = Vec::new();
    let mut rest = tex;
    while let Some((start, number, body_start)) = find_cloze(rest) {
        let Some(len) = cloze_end(&rest[body_start..]) else { break };
        pieces.push(wrap(&rest[..start]));
        let (answer, hint) = split_hint(&rest[body_start..body_start + len]);
        let hint = hint.map(|h| format!("::{h}")).unwrap_or_default();
        pieces.push(format!("{{{{c{number}::{}{hint}}}}}", wrap(answer)));
        rest = &rest[body_start + len + 2..];
    }
    pieces.push(wrap(rest));
    pieces.retain(|p| !p.is_empty());
    pieces.join(" ")
}

/// Replace `[sound:file.mp3]` with a tag read like `<img>`, so the file name is
/// checked the same way.
fn mark_sounds(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(start) = rest.find("[sound:") {
        let Some(end) = rest[start..].find(']') else { break };
        out.push_str(&rest[..start]);
        let name = &rest[start + "[sound:".len()..start + end];
        let name = name.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
        out.push_str(&format!(r#"<{SOUND_TAG} src="{name}">"#));
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

fn push_text(out: &mut String, raw: &str, in_code: bool) {
    // HTML collapses all whitespace, including newlines in the source.
    let decoded = decode_entities(raw);
    let mut prev_space = out.ends_with([' ', '\n']);
    let chars: Vec<char> = decoded.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
            continue;
        }
        prev_space = false;
        if !in_code && needs_escape(c, chars.get(i.wrapping_sub(1)), chars.get(i + 1)) {
            out.push('\\');
        }
        out.push(c);
    }
}

fn needs_escape(c: char, before: Option<&char>, after: Option<&char>) -> bool {
    match c {
        // `$` would otherwise start math.
        '\\' | '*' | '`' | '[' | ']' | '~' | '$' => true,
        // `_` only emphasizes at word boundaries, so `snake_case` stays readable.
        '_' => !(before.is_some_and(|c| c.is_alphanumeric()) && after.is_some_and(|c| c.is_alphanumeric())),
        _ => false,
    }
}

/// Trim lines, drop blank ones (a blank line ends an amgi card) and bare bullets,
/// escape lines that would otherwise start a new card, a quote or read as tags, start
/// the lines inside quotes with `>`, and indent those continuing a list item.
fn tidy(s: &str) -> String {
    #[derive(PartialEq)]
    enum Open {
        Quote,
        Indent,
    }
    // What's open, and whether it opened on the line being read.
    let mut open: Vec<(Open, bool)> = Vec::new();
    let mut lines = Vec::new();
    for line in s.lines() {
        open.iter_mut().for_each(|(_, fresh)| *fresh = false);
        let mut text = String::new();
        for c in line.chars() {
            match c {
                QUOTE_OPEN => open.push((Open::Quote, true)),
                INDENT_OPEN => open.push((Open::Indent, true)),
                QUOTE_CLOSE | INDENT_CLOSE => {
                    let kind = if c == QUOTE_CLOSE { Open::Quote } else { Open::Indent };
                    if let Some(at) = open.iter().rposition(|(o, _)| *o == kind) {
                        open.remove(at);
                    }
                }
                NO_SUMMARY => text.push_str(" Details"),
                c => text.push(c),
            }
        }
        let l = text.trim();
        if l.is_empty() || l == "-" {
            continue;
        }
        let l = match l.get(..2) {
            Some("Q:" | "A:" | "C:") => format!("{}\\{}", &l[..1], &l[1..]),
            _ if l.starts_with('>') || crate::parser::tag_line(l).is_some() => format!("\\{l}"),
            _ => l.to_string(),
        };
        // A quote holds the line it opens on; an indent starts on the next.
        let applies: Vec<&Open> = open.iter().filter(|(o, fresh)| *o == Open::Quote || !fresh).map(|(o, _)| o).collect();
        lines.push(prefix(&applies) + l.as_str());
    }
    // Quote markers and list indents, outermost first. A quote may be indented by at
    // most three spaces, so deeper list indents before it are capped there.
    fn prefix(open: &[&Open]) -> String {
        let mut out = String::new();
        for o in open {
            match o {
                Open::Quote if out.trim().is_empty() => out = format!("{}> ", &out[..out.len().min(3)]),
                Open::Quote => {
                    out.truncate(out.trim_end().len());
                    out.push_str("> ");
                }
                Open::Indent => out.push_str("  "),
            }
        }
        out
    }
    lines.join("\n")
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest[1..].find(';').filter(|&n| n <= 10).and_then(|n| {
            let entity = &rest[1..1 + n];
            let c = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let code = match entity.strip_prefix('#') {
                        Some(hex) if hex.starts_with(['x', 'X']) => u32::from_str_radix(&hex[1..], 16).ok(),
                        Some(dec) => dec.parse().ok(),
                        None => None,
                    };
                    char::from_u32(code?)?
                }
            };
            Some((c, n + 2))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Convert Anki cloze markers in Markdown from [`html_to_markdown`] to amgi
/// deletions. Returns the text and the Anki cloze number of each deletion, in order.
/// Nested clozes are flattened into their parent. Deletions whose number `keep`
/// rejects, such as suspended ones, become plain text.
pub fn convert_clozes(markdown: &str, keep: impl Fn(u32) -> bool) -> (String, Vec<u32>) {
    let mut out = String::new();
    let mut numbers = Vec::new();
    let mut rest = markdown;
    while let Some((start, number, body_start)) = find_cloze(rest) {
        let Some(body_len) = cloze_end(&rest[body_start..]) else { break };
        out.push_str(&rest[..start]);
        let body = &rest[body_start..body_start + body_len];
        let (answer, hint) = split_hint(body);
        if !keep(number) {
            out.push_str(&flatten_clozes(answer));
            rest = &rest[body_start + body_len + 2..];
            continue;
        }
        out.push('[');
        out.push_str(&escape_bar(&flatten_clozes(answer)));
        if let Some(hint) = hint.map(str::trim).filter(|h| !h.is_empty()) {
            out.push('|');
            out.push_str(&escape_bar(&flatten_clozes(hint)));
        }
        out.push(']');
        numbers.push(number);
        rest = &rest[body_start + body_len + 2..];
    }
    out.push_str(rest);
    (out, numbers)
}

/// Position of the next `{{cN::`, its number and where its body starts.
fn find_cloze(s: &str) -> Option<(usize, u32, usize)> {
    let mut from = 0;
    while let Some(i) = s[from..].find("{{c").map(|i| i + from) {
        let digits = s[i + 3..].bytes().take_while(u8::is_ascii_digit).count();
        let after = i + 3 + digits;
        if digits > 0 && s[after..].starts_with("::") {
            return Some((i, s[i + 3..after].parse().ok()?, after + 2));
        }
        from = i + 3;
    }
    None
}

/// Length of a cloze body up to its matching `}}`, skipping nested clozes.
fn cloze_end(body: &str) -> Option<usize> {
    let mut depth = 0;
    let mut i = 0;
    while i < body.len() {
        if body[i..].starts_with("{{") {
            depth += 1;
            i += 2;
        } else if body[i..].starts_with("}}") {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
            i += 2;
        } else {
            i += body[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    None
}

/// Split `answer::hint` at the first top-level `::`.
fn split_hint(body: &str) -> (&str, Option<&str>) {
    let mut depth = 0;
    let mut split = None;
    let mut i = 0;
    while i < body.len() {
        let rest = &body[i..];
        if rest.starts_with("{{") {
            depth += 1;
            i += 2;
        } else if rest.starts_with("}}") {
            depth -= 1;
            i += 2;
        } else if depth == 0 && rest.starts_with("::") {
            split = Some(i);
            break;
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    match split {
        Some(i) => (&body[..i], Some(&body[i + 2..])),
        None => (body, None),
    }
}

fn flatten_clozes(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((start, _, body_start)) = find_cloze(rest) {
        let Some(len) = cloze_end(&rest[body_start..]) else { break };
        out.push_str(&rest[..start]);
        out.push_str(&flatten_clozes(split_hint(&rest[body_start..body_start + len]).0));
        rest = &rest[body_start + len + 2..];
    }
    out.push_str(rest);
    out
}

/// `|` separates a hint in amgi; escape it unless already escaped or in code.
fn escape_bar(s: &str) -> String {
    let (mut out, mut escaped, mut in_code, mut skip_to) = (String::new(), false, false, 0);
    for (i, c) in s.char_indices() {
        match c {
            // Math keeps `|` as TeX, such as `|x|`.
            _ if i < skip_to => {}
            _ if escaped => escaped = false,
            '\\' if !in_code => escaped = true,
            '`' => in_code = !in_code,
            '$' if !in_code => skip_to = crate::parser::math_len(&s[i..]).map_or(0, |len| i + len),
            '|' if !in_code => out.push('\\'),
            _ => {}
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(html: &str) -> String {
        html_to_markdown(html, &mut Media::default())
    }

    #[test]
    fn templates() {
        let fields = HashMap::from([("Front", "hi"), ("Back", "<b>yo</b>"), ("Extra", "")]);
        assert_eq!(render_template("{{Front}}", &fields), "hi");
        assert_eq!(render_template("{{text:Back}}!", &fields), "yo!");
        assert_eq!(render_template("a{{#Extra}}[{{Extra}}]{{/Extra}}b", &fields), "ab");
        assert_eq!(render_template("{{^Extra}}none{{/Extra}}", &fields), "none");
        assert_eq!(render_template("{{#Front}}{{^Back}}x{{/Back}}y{{/Front}}", &fields), "y");
        assert_eq!(render_template("{{type:Back}}{{Missing}}", &fields), "");
        // On the answer side, the typing box shows the correct answer.
        assert_eq!(answer_template("{{Front}}<hr id=answer>{{type:Back}}"), "{{Front}}<hr id=answer>{{Back}}");
        assert_eq!(answer_template("{{ type:nc:Back }}{{type:cloze:Text}}"), "{{Back}}{{cloze:Text}}");
        assert_eq!(render_template("{{kana:F}}|{{kanji:F}}", &HashMap::from([("F", "日本[にほん] 語[ご]")])), "にほんご|日本語");
    }

    #[test]
    fn html() {
        assert_eq!(md("one<br>two<div>three</div>"), "one\ntwo\nthree");
        assert_eq!(md("<b>bold</b> &amp; <i>it</i>&nbsp;&#x41;&#66;"), "**bold** & *it* AB");
        assert_eq!(md("a  \n b<br><br><br>c"), "a b\nc");
        assert_eq!(md("2*3 [x] snake_case _x_ <code>v[0]*2</code>"), r"2\*3 \[x\] snake_case \_x\_ `v[0]*2`");
        assert_eq!(md("<style>.x{}</style>Q: real<!-- c -->"), r"Q\: real");
        assert_eq!(md("x < y &bogus; z"), "x < y &bogus; z");
        assert_eq!(md("text<br>#hashtag"), "text\n\\#hashtag");
        let mut media = Media { prefix: "../media/".into(), ..Media::default() };
        let html = r#"<img src="a.png">hi [sound:a.mp3]<IMG class=x SRC='b &amp; c.jpg'/><img src=../x.png><img data-src=no>"#;
        assert_eq!(html_to_markdown(html, &mut media), "![](../media/a.png)hi ![](../media/a.mp3)![](<../media/b & c.jpg>)");
        assert_eq!(media.images.iter().collect::<Vec<_>>(), ["a.png", "b & c.jpg"]);
        assert_eq!(media.sounds.iter().collect::<Vec<_>>(), ["a.mp3"]);
        // Names are kept literally; ones that could leave the media folder are dropped.
        let html = r#"[sound:my "word" & x.mp3][sound:<x>.mp3][sound:../a.mp3][sound:https://x.org/a.mp3] [sound:"#;
        assert_eq!(html_to_markdown(html, &mut media), r#"![](<../media/my "word" & x.mp3>) \[sound:"#);
        assert_eq!(media.sounds.iter().collect::<Vec<_>>(), ["a.mp3", r#"my "word" & x.mp3"#]);
        assert_eq!(md("<img src=https://x.org/a.png>"), "![](https://x.org/a.png)");
        // Ruby readings follow their text.
        assert_eq!(md("<ruby>日本<rt>にほん</rt></ruby>語"), "日本（にほん）語");
        assert_eq!(md("<ruby>漢<rp>(</rp><rt>かん</rt><rp>)</rp></ruby>"), "漢（かん）");
    }

    #[test]
    fn details_fold_and_blockquotes_quote() {
        assert_eq!(
            md("dog<details><summary>Notes</summary>Some <b>text</b><ul><li>one</li></ul></details>after"),
            "dog\n> [!note]- Notes\n> Some **text**\n> - one\nafter"
        );
        assert_eq!(md("<details open> <summary>A</summary>x</details>"), "> [!note]+ A\n> x");
        // Without a summary first, the fold is titled as a browser titles it; a summary
        // later is a line.
        assert_eq!(md("<details>x<summary>A</summary>y</details>"), "> [!note]- Details\n> x\n> A\n> y");
        assert_eq!(
            md("<blockquote>a<details><summary>B</summary>c</details></blockquote>"),
            "> a\n>> [!note]- B\n>> c"
        );
        // Stray closing tags are ignored, and text starting `>` stays text.
        assert_eq!(md("a</details></blockquote>b"), "a\nb");
        assert_eq!(md("&gt; not a quote"), "\\> not a quote");
        // Folds side by side, and inside each other.
        assert_eq!(md("<details><summary>A</summary>1</details><details><summary>B</summary>2</details>"), "> [!note]- A\n> 1\n> [!note]- B\n> 2");
        assert_eq!(
            md("<details><summary>Outer</summary>a<details><summary>Inner</summary>b</details>c</details>"),
            "> [!note]- Outer\n> a\n>> [!note]- Inner\n>> b\n> c"
        );
        assert!(super::has_attribute("details open", "open"));
        assert!(super::has_attribute("details class=x OPEN=\"\"", "open"));
        assert!(!super::has_attribute("details class=opened", "open"));
    }

    #[test]
    fn list_items_keep_their_blocks() {
        // The first block stays on the bullet; the rest is indented under it.
        assert_eq!(md("<ul><li><div>to run</div><div>He runs every morning.</div></li><li>to flow</li></ul>"), "- to run\n  He runs every morning.\n- to flow");
        // An item holding only a fold has no bullet of its own.
        assert_eq!(md("<ul><li><details><summary>Notes</summary>x</details></li><li>next</li></ul>"), "  > [!note]- Notes\n  > x\n- next");
        // A quote can be indented by at most three spaces.
        assert_eq!(md("<ul><li>a<ul><li>b<details><summary>N</summary>c</details></li></ul></li></ul>"), "- a\n  - b\n   > [!note]- N\n   > c");
    }

    #[test]
    fn styled_bold() {
        assert_eq!(md(r#"<div><span style="font-weight: bold;">1. </span>to run</div>"#), "**1.** to run");
        assert_eq!(md(r#"<span style="color: red; FONT-WEIGHT:700">a</span><span style="font-weight: 400">b</span>"#), "**a**b");
        assert_eq!(md("<b>x </b>y<b> </b>z"), "**x** y z");
        assert!(!super::bold_style("font-weight: normal; color: bold"));
    }

    #[test]
    fn yomitan_glossaries() {
        // One dictionary, with a list of senses and a fold of notes.
        let one = r#"<div style="text-align: left;" class="yomitan-glossary"><ul><li data-dictionary="Jitendex"><i>(Jitendex)</i> <span><div class="gloss-sc-div"><ul class="gloss-sc-ul"><li class="gloss-sc-li">to run</li><li class="gloss-sc-li">to flow</li></ul></div><details class="gloss-sc-details"><summary class="gloss-sc-summary">Notes</summary><div class="gloss-sc-div">Often written in kana.</div></details></span></li></ul></div>"#;
        assert_eq!(md(one), "- *(Jitendex)*\n  - to run\n  - to flow\n  > [!note]- Notes\n  > Often written in kana.");
        // Several, one numbering its senses in bold text rather than a list.
        let several = r#"<div style="text-align: left;" class="yomitan-glossary"><ol><li data-dictionary="A"><i>(A)</i> <div><span style="font-weight: bold;">1. </span>to run</div><div><span style="font-weight: bold;">2. </span>to manage</div></li><li data-dictionary="B"><i>(B)</i> to run; to dash<details><summary>Examples</summary><div lang="ja">毎朝走る。</div><div>I run every morning.</div></details></li></ol></div>"#;
        assert_eq!(
            md(several),
            "- *(A)*\n  **1.** to run\n  **2.** to manage\n- *(B)* to run; to dash\n  > [!note]- Examples\n  > 毎朝走る。\n  > I run every morning."
        );
    }

    #[test]
    fn math() {
        // MathJax becomes `$…$`, unescaped; plain dollars are escaped.
        assert_eq!(md(r"For \(T \in \mathcal{L}(V, W)\) and x_1 * 2"), r"For $T \in \mathcal{L}(V, W)$ and x_1 \* 2");
        assert_eq!(md(r"\[\sum_{i=1}^n i\]"), r"$$\sum_{i=1}^n i$$");
        assert_eq!(md(r"\(a&nbsp;&lt;&nbsp;b<br>\)"), r"$a < b$");
        assert_eq!(md("$47.5 billion"), r"\$47.5 billion");
        // A cloze inside math holds math of its own.
        let html = r"\(\alpha + \beta = {{c1::-\frac{b}{a} }}\) and {{c2::\(|x|\)::abs}}";
        let (text, numbers) = convert_clozes(&md(html), |_| true);
        assert_eq!(text, r"$\alpha + \beta =$ [$-\frac{b}{a}$] and [$|x|$|abs]");
        assert_eq!(numbers, [1, 2]);
        let cards = crate::parser::parse(&format!("C: {text}")).cards;
        assert_eq!(cards[0].front, r"$\alpha + \beta =$ **[…]** and $|x|$");
    }

    #[test]
    fn clozes() {
        let (text, numbers) = convert_clozes(&md("The {{c1::capital}} of [x] is {{c2::Paris::city}}, {{c1::a|b}}."), |_| true);
        assert_eq!(text, r"The [capital] of \[x\] is [Paris|city], [a\|b].");
        assert_eq!(numbers, [1, 2, 1]);
        // A suspended deletion is no longer a gap.
        let (text, numbers) = convert_clozes("{{c1::a}} {{c2::b::hint}} {{c3::c}}", |n| n != 2);
        assert_eq!((text.as_str(), numbers), ("[a] b [c]", vec![1, 3]));
        let (text, numbers) = convert_clozes("{{c1::outer {{c2::inner::h}} end}} {{c3::x::y::z}} {{c1::open", |_| true);
        assert_eq!(text, "[outer inner end] [x|y::z] {{c1::open");
        assert_eq!(numbers, [1, 3]);
    }
}
