//! The approval tick: `- [ ] Plan approved` becomes `- [x] Plan approved` inside the
//! `## Planning gate checklist` section, and every other byte is kept. Lines in a fenced code
//! block are examples, never the heading or the approval line, and a document whose fences cannot
//! be placed is refused as having no approval line. So is one with a lone carriage return, or
//! with an approval line after what may be another heading. Pure, no IO.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticked {
    pub bytes: Vec<u8>,
    /// False when the line was already ticked and the bytes are returned as given.
    pub changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickError {
    /// No approval line in the checklist section.
    Missing,
    /// Two or more approval lines, ticked or not: the intended one cannot be known.
    Duplicated,
    NotUtf8,
}

const HEADING: &str = "## Planning gate checklist";
const LABEL: &[u8] = b"Plan approved";

struct Found {
    /// Index of the byte between `[` and `]`.
    mark_at: usize,
    ticked: bool,
}

/// Strict `- [ ] Plan approved` (mark space, `x` or `X`), no indent. Anything after the label
/// must not continue a word, so `Plan approvedX` is a different line.
fn approval_state(line: &str) -> Option<bool> {
    let b = line.as_bytes();
    if b.len() < 6 || &b[..3] != b"- [" || b[4] != b']' || b[5] != b' ' {
        return None;
    }
    let ticked = match b[3] {
        b' ' => false,
        b'x' | b'X' => true,
        _ => return None,
    };
    let after = b[6..].strip_prefix(LABEL)?;
    let continues_word = after
        .first()
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c >= 0x80);
    (!continues_word).then_some(ticked)
}

/// The open code fence, if any: its character, length and indent.
#[derive(Default)]
struct Fence(Option<(u8, usize, usize)>);

impl Fence {
    /// Takes the next line; true when it is part of a fenced block, fence lines included.
    ///
    /// `None` when that cannot be told. An indented fence may belong to a list item, which is
    /// not parsed here, and such a fence ends with the item. While every later line that is not
    /// blank is indented at least as deep, both readings agree up to and after the closing
    /// fence. A shallower line is where they may part, so nothing from there on is trusted.
    /// An unindented fence cannot be in a list item, so it is never in doubt.
    fn covers(&mut self, line: &str) -> Option<bool> {
        let body = line.trim_start_matches(' ');
        let indent = line.len() - body.len();
        let mark = body.bytes().next().filter(|c| matches!(c, b'`' | b'~'));
        let run = mark.map_or(0, |m| body.bytes().take_while(|b| *b == m).count());
        let fence_like = indent <= 3 && run >= 3;
        if let Some((open, len, depth)) = self.0 {
            if indent < depth && !line.trim_matches([' ', '\t']).is_empty() {
                return None;
            }
            let closes = fence_like
                && mark == Some(open)
                && run >= len
                && body[run..].trim_matches([' ', '\t']).is_empty();
            if closes {
                self.0 = None;
            }
            return Some(true);
        }
        let opens = fence_like && !(mark == Some(b'`') && body[run..].contains('`'));
        if opens {
            self.0 = mark.map(|m| (m, run, indent));
        }
        Some(opens)
    }
}

#[derive(Clone, Copy, Default)]
enum Section {
    #[default]
    Outside,
    Inside,
    /// Something that may or may not have ended the section: no line here can be trusted.
    Doubtful,
}

/// What the line above leaves for a run of `-` or `=` to underline.
#[derive(Clone, Copy, Default)]
enum Above {
    /// No paragraph: the run is not a heading.
    #[default]
    Closed,
    /// An unindented list item, which only an indented run can underline.
    Item,
    /// Anything else, taken to be paragraph text.
    Text,
}

/// Follows the checklist section through the lines outside every fence.
///
/// Only an unindented `#` or `##` heading is certain: the exact checklist heading enters the
/// section, any other leaves it. An indented one may sit inside a list item, and a setext
/// underline is a heading or not according to blocks that are not parsed here, so either of
/// them leaves a section doubtful until the next certain heading. Nothing but the exact
/// unindented heading ever enters it.
#[derive(Default)]
struct Headings {
    section: Section,
    above: Above,
    /// A list item may still be open, so a deeply indented line may belong to it.
    list_open: bool,
}

impl Headings {
    /// Takes the next line outside every fence. True when it underlines the paragraph above as
    /// far as can be told, which is also how a heading line is made out of that paragraph.
    fn take(&mut self, line: &str) -> bool {
        let body = line.trim_start_matches([' ', '\t']);
        let indent = line.len() - body.len();
        let level = atx_level(body).filter(|l| *l <= 2);
        // Four spaces or a tab make code, unless a list item holds the line.
        let deep = indent > 3 || line[..indent].contains('\t');
        let level = level.filter(|_| !deep || self.list_open);
        let underlined = is_underline(body)
            && match self.above {
                Above::Closed => false,
                Above::Item => indent > 0,
                Above::Text => true,
            };
        match level {
            Some(_) if indent == 0 => {
                self.section = if line.trim_end() == HEADING {
                    Section::Inside
                } else {
                    Section::Outside
                };
            }
            heading => {
                let hidden = inside_container(body);
                if (heading.is_some() || underlined || hidden)
                    && matches!(self.section, Section::Inside)
                {
                    self.section = Section::Doubtful;
                }
            }
        }
        let item = indent == 0
            && line.starts_with(['-', '*', '+'])
            && list_marker(line).is_some_and(|t| !t.trim().is_empty());
        let heading_line = atx_level(body).is_some() && indent <= 3;
        // Only an unindented line that is not an item, and follows a break, ends the list.
        if list_marker(body).is_some() {
            self.list_open = true;
        } else if indent == 0 && matches!(self.above, Above::Closed) && !body.is_empty() {
            self.list_open = false;
        }
        // A rule of three or more dashes that underlines nothing is a break, which ends the
        // paragraph.
        let rule = indent == 0 && body.len() >= 3 && body.starts_with('-') && is_underline(body);
        self.above = if heading_line || rule || body.trim_matches([' ', '\t']).is_empty() {
            Above::Closed
        } else if item {
            Above::Item
        } else {
            Above::Text
        };
        underlined
    }
}

/// The text after a list marker, when the line starts with one.
fn list_marker(body: &str) -> Option<&str> {
    if let Some(r) = body
        .strip_prefix(['-', '*', '+'])
        .filter(|r| r.starts_with([' ', '\t']))
    {
        return Some(r);
    }
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let rest = body[digits..].strip_prefix(['.', ')'])?;
    (digits > 0 && rest.starts_with([' ', '\t'])).then_some(rest)
}

/// True when a line's block quote or list item markers leave a heading or an underline: the
/// heading of a nested block, which no line here can place.
fn inside_container(mut body: &str) -> bool {
    let mut nested = false;
    loop {
        let rest = if let Some(r) = body.strip_prefix('>') {
            r
        } else if let Some(r) = list_marker(body) {
            r
        } else {
            break;
        };
        nested = true;
        body = rest.trim_start_matches([' ', '\t']);
    }
    nested && (atx_level(body).is_some_and(|l| l <= 2) || is_underline(body))
}

/// HTML that a reader does not see as the lines it is written in: a comment, a block that runs
/// to its own closing text such as `<pre>` or `<?`, a raw-text element, or any block that starts
/// with a tag, which runs to the next blank line. A line that merely looks like one is refused
/// too, so doubt only ever removes a line.
///
/// The open parts nest, so they are kept as a stack read from the bottom: at most a tag block,
/// then what is open inside it.
#[derive(Default)]
struct Html {
    stack: Vec<Frame>,
    /// Something was left open where the markdown block around it ended, so what a reader sees
    /// of every later line cannot be told.
    doomed: bool,
    /// An earlier line of this paragraph left a backtick without a closing one, so which later
    /// backticks close a code span, and what that span holds, cannot be told.
    ticks_open: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// Runs to the next blank line.
    Block,
    /// Runs to a line holding `close`.
    Until {
        close: &'static str,
        /// A block that starts its line, which a blank line does not end. Otherwise the element
        /// was opened in the middle of a line, and the markdown block around it ends at a blank
        /// line while it stays open.
        starts: bool,
        /// Where reading went on after the opener, on the line it was found and not after.
        opened: Option<usize>,
        /// In a script: a comment has been opened and not ended.
        escaped: bool,
    },
    /// `inline` is false only for a comment that starts its line, which is a block of its own
    /// and runs through blank lines to its end.
    Comment { inline: bool },
}

const PRE_CLOSE: &str = "</pre>";
const SCRIPT_CLOSE: &str = "</script>";

/// Tags that hold their contents as text, and the exact closing tag that ends them. The first
/// four start a markdown block that ends at the closing text of any of the four.
const RAW_TAGS: [(&str, &str); 11] = [
    ("<pre", PRE_CLOSE),
    ("<script", SCRIPT_CLOSE),
    ("<style", "</style>"),
    ("<textarea", "</textarea>"),
    ("<iframe", "</iframe>"),
    ("<noscript", "</noscript>"),
    ("<noembed", "</noembed>"),
    ("<noframes", "</noframes>"),
    ("<title", "</title>"),
    ("<xmp", "</xmp>"),
    // Never closes: whatever follows is text.
    ("<plaintext", ""),
];
const BLOCK_TAGS: usize = 4;

/// Only these hold `<!--` as plain text. Everything else that runs to a closing text can have a
/// comment opened inside it.
fn holds_text(close: &str) -> bool {
    close != PRE_CLOSE && RAW_TAGS.iter().any(|(_, c)| *c == close)
}

fn is_block_close(close: &str) -> bool {
    RAW_TAGS[..BLOCK_TAGS].iter().any(|(_, c)| *c == close)
}

/// A tag name ends at one of these, or at the end of the line. Browsers ignore a self-closing
/// slash on these tags.
fn ends_name(c: Option<&u8>) -> bool {
    c.is_none_or(|c| matches!(c, b' ' | b'\t' | b'>' | b'/' | b'\r' | 0x0c))
}

/// What opens next in a stretch of text.
#[derive(Clone, Copy)]
enum Open {
    Comment(usize),
    Raw {
        at: usize,
        close: &'static str,
        len: usize,
    },
}

/// Searches one lower-cased line. A search remembers where it last found its needle, so a
/// repeated one costs nothing until the position passes that point and the line is read once
/// per needle, however many openers it holds.
struct Scan {
    lower: Vec<u8>,
    /// Needle, the position searched from, and what it found.
    memo: Vec<(&'static str, usize, Option<usize>)>,
}

impl Scan {
    fn cached(
        &mut self,
        key: &'static str,
        from: usize,
        search: impl Fn(&[u8], usize) -> Option<usize>,
    ) -> Option<usize> {
        if let Some((_, was, found)) = self.memo.iter().find(|(k, ..)| *k == key) {
            if *was <= from && found.is_none_or(|f| f >= from) {
                return *found;
            }
        }
        let found = search(&self.lower, from);
        self.memo.retain(|(k, ..)| *k != key);
        self.memo.push((key, from, found));
        found
    }

    fn find(&mut self, needle: &'static str, from: usize) -> Option<usize> {
        self.cached(needle, from, |l, f| {
            let n = needle.as_bytes();
            l.get(f..)?
                .windows(n.len())
                .position(|w| w == n)
                .map(|i| i + f)
        })
    }

    /// The first opening tag `open` at or after `from`, its name ended properly.
    fn tag(&mut self, open: &'static str, from: usize) -> Option<usize> {
        self.cached(open, from, |l, f| {
            let n = open.as_bytes();
            let mut at = f;
            while let Some(i) = l.get(at..)?.windows(n.len()).position(|w| w == n) {
                if ends_name(l.get(at + i + n.len())) {
                    return Some(at + i);
                }
                at += i + 1;
            }
            None
        })
    }

    /// The first raw-text opener at or after `from`.
    fn raw_open(&mut self, from: usize, with_pre: bool) -> Option<Open> {
        let mut best: Option<Open> = None;
        for (open, close) in RAW_TAGS.iter().filter(|(o, _)| with_pre || *o != "<pre") {
            let Some(at) = self.tag(open, from) else {
                continue;
            };
            if best.is_none_or(|b| at < open_at(&b)) {
                best = Some(Open::Raw {
                    at,
                    close,
                    len: open.len(),
                });
            }
        }
        best
    }

    /// The earlier of a comment and a raw-text opener at or after `from`. A `<pre>` in the
    /// middle of a line opens nothing that hides a line, so it is never looked for.
    fn next_open(&mut self, from: usize) -> Option<Open> {
        let raw = self.raw_open(from, false);
        match (self.find("<!--", from), raw) {
            (Some(c), Some(Open::Raw { at, .. })) if at < c => raw,
            (Some(c), _) => Some(Open::Comment(c)),
            (None, raw) => raw,
        }
    }
}

/// White space as markdown readers take it: Unicode white space and the byte order mark.
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// Where a tag, comment, processing instruction or declaration that starts at `at` ends
/// (exclusive), if it does on this line. A tag ends at the first `>` outside quotes.
fn stretch_end(src: &[u8], at: usize) -> Option<usize> {
    let find = |from: usize, end: &[u8]| {
        let rest = src.get(from..)?;
        rest.windows(end.len())
            .position(|w| w == end)
            .map(|i| from + i + end.len())
    };
    let rest = &src[at..];
    if rest.starts_with(b"<!--") {
        return find(at + 4, b"-->");
    }
    if rest.starts_with(b"<?") {
        return find(at + 2, b"?>");
    }
    if rest.len() >= 9 && rest[..9].eq_ignore_ascii_case(b"<![cdata[") {
        return find(at + 9, b"]]>");
    }
    let mut quote = None;
    for (i, c) in src.iter().enumerate().skip(at + 1) {
        match (quote, *c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(*c),
            (None, b'>') => return Some(i + 1),
            (None, _) => {}
        }
    }
    None
}

/// The line lower-cased. In a paragraph line, what markdown shows as text and not as HTML
/// (code spans and backslash escapes) is blanked out, so nothing in it opens or closes. Reading
/// goes left to right as markdown does: a backslash is literal inside a code span. A backtick
/// inside a tag, comment or declaration, or one of those left open at the end of the line,
/// leaves markdown's reading unclear, so nothing is blanked then. Also says whether a backtick
/// run found no closing run, or that doubt.
fn lowered(line: &str, paragraph: bool) -> (Vec<u8>, bool) {
    let plain = line.to_ascii_lowercase().into_bytes();
    if !paragraph {
        return (plain, false);
    }
    let mut out = plain.clone();
    let src = line.as_bytes();
    // Where the runs of backticks of each length start, in order.
    let mut runs: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut i = 0;
    while i < src.len() {
        if src[i] == b'`' {
            let n = src[i..].iter().take_while(|b| **b == b'`').count();
            runs.entry(n).or_default().push(i);
            i += n;
        } else {
            i += 1;
        }
    }
    let mut unpaired = false;
    i = 0;
    while i < src.len() {
        let next = src.get(i + 1);
        match src[i] {
            // Anything after `<` may start an address that is an autolink, so any `<` that is not
            // followed by white space starts a stretch.
            b'<' if next.is_some_and(|c| !c.is_ascii_whitespace()) => match stretch_end(src, i) {
                Some(end) if !src[i..end].contains(&b'`') => {
                    i = end;
                    continue;
                }
                _ => return (plain, true),
            },
            b'\\' if next.is_some_and(u8::is_ascii_punctuation) => {
                out[i..i + 2].fill(b'_');
                i += 1;
            }
            b'`' => {
                let n = src[i..].iter().take_while(|b| **b == b'`').count();
                let closer = runs.get(&n).and_then(|starts| {
                    let k = starts.partition_point(|s| *s < i + n);
                    starts.get(k).copied()
                });
                match closer {
                    Some(j) => {
                        out[i..j + n].fill(b'_');
                        i = j + n - 1;
                    }
                    None => {
                        unpaired = true;
                        i += n - 1;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    (out, unpaired)
}

/// How many bytes of block quote and list item markers start a line, white space included.
fn container_prefix(body: &str) -> usize {
    let mut at = 0;
    loop {
        let rest = body[at..].trim_start_matches([' ', '\t']);
        let lead = body.len() - at - rest.len();
        let marker = if rest.starts_with('>') {
            1
        } else if let Some(r) = rest
            .strip_prefix(['-', '*', '+'])
            .filter(|r| r.starts_with([' ', '\t']))
        {
            rest.len() - r.len()
        } else {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            match rest[digits..].strip_prefix(['.', ')']) {
                Some(r) if digits > 0 && r.starts_with([' ', '\t']) => rest.len() - r.len(),
                _ => return at,
            }
        };
        at += lead + marker;
    }
}

/// Block tags whose line starts an HTML block that a blank line ends.
const BLOCK_NAMES: &[&str] = &[
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
    "source",
];

/// Whether the rest of a tag, after its name, ends in a `>` outside quotes with nothing but
/// white space after it.
fn only_a_tag(rest: &str) -> bool {
    let mut quote = None;
    for (at, c) in rest.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return rest[at + 1..].trim_matches(is_space).is_empty(),
            (None, _) => {}
        }
    }
    false
}

/// Whether a line that starts with `<` starts an HTML block rather than a paragraph. A line of
/// a tag and then text is a paragraph. A tag alone on its line is a block even where markdown
/// would not let it interrupt a paragraph, which only ever hides more.
fn starts_block(body: &str) -> bool {
    if !body.starts_with('<') {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    let strict_end = |r: &str| r.is_empty() || r.starts_with(is_space) || r.starts_with('>');
    let raw = RAW_TAGS[..BLOCK_TAGS]
        .iter()
        .any(|(open, _)| lower.strip_prefix(open).is_some_and(strict_end));
    let declaration = lower.starts_with("<?")
        || lower.starts_with("<!--")
        || lower.starts_with("<![cdata[")
        || lower
            .strip_prefix("<!")
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic()));
    let tag = lower.strip_prefix("</").or_else(|| lower.strip_prefix('<'));
    let name: String = tag
        .map(|t| {
            t.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect()
        })
        .unwrap_or_default();
    let after_name = tag.map_or("", |t| &t[name.len()..]);
    let named = BLOCK_NAMES.contains(&name.as_str())
        && (strict_end(after_name) || after_name.starts_with("/>"));
    let alone = name.starts_with(|c: char| c.is_ascii_alphabetic()) && only_a_tag(after_name);
    // A control character in a tag line is no markup a plan has a use for.
    let control = lower.chars().any(|c| c.is_control() && c != '\t');
    raw || declaration || named || alone || control
}

fn contains(hay: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    hay.windows(n.len()).any(|w| w == n)
}

impl Html {
    /// Takes the next line outside every fence. True when the line starts in, or is, HTML.
    fn covers(&mut self, line: &str) -> bool {
        if self.doomed {
            return true;
        }
        if line.trim_matches([' ', '\t']).is_empty() {
            return self.blank();
        }
        let started_open = !self.stack.is_empty();
        // A block quote or list item may hold an HTML block, so the marks are looked past.
        let lead = line.len() - line.trim_start_matches([' ', '\t']).len();
        let marked = lead + container_prefix(&line[lead..]);
        let body_at = line.len() - line[marked..].trim_start_matches([' ', '\t']).len();
        let body = &line[body_at..];
        let tag = body
            .strip_prefix('<')
            .and_then(|r| r.chars().next())
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        let comment_start = !started_open && body.starts_with("<!--");
        let block_start = !started_open && !comment_start && starts_block(body);
        // Lines of an HTML block are read as HTML; any other is a paragraph, where code spans
        // and escapes keep text from being HTML.
        let html_line = match self.stack.first() {
            None => comment_start || block_start,
            Some(Frame::Block) => true,
            Some(Frame::Until { starts, .. }) => *starts,
            Some(Frame::Comment { inline }) => !inline,
        };
        // A line that continues something already open is read as HTML throughout: where a
        // comment or element opened earlier ends is not for a code span to say.
        let paragraph = !started_open && !html_line;
        let (lower, unpaired) = if self.ticks_open && paragraph {
            // Which backticks close which is unknown: nothing is blanked.
            (line.to_ascii_lowercase().into_bytes(), true)
        } else {
            lowered(line, paragraph)
        };
        self.ticks_open |= unpaired && paragraph;
        let mut scan = Scan {
            lower,
            memo: Vec::new(),
        };
        let mut pos = 0;
        if comment_start {
            self.stack.push(Frame::Comment { inline: false });
            pos = body_at + 4;
        } else if block_start {
            let (frame, skip) = Self::start_of(body, body_at);
            self.stack.push(frame);
            pos = body_at + skip;
        }
        self.run(&mut scan, line, pos);
        self.end_line(&scan.lower);
        started_open || tag
    }

    /// A blank line ends a tag block and nothing else. Whatever is open in a block that a blank
    /// line ends stays open for good, as a comment or an element in a paragraph does.
    fn blank(&mut self) -> bool {
        self.ticks_open = false;
        match self.stack.first() {
            None => return false,
            Some(Frame::Block) if self.stack.len() == 1 => {
                self.stack.clear();
                return false;
            }
            Some(Frame::Until { starts: true, .. } | Frame::Comment { inline: false }) => {}
            Some(_) => self.doomed = true,
        }
        true
    }

    /// What is left at the end of a line: the markdown block of the four tags that start with
    /// one ends at a line holding the closing text of any of them. Whatever is open inside the
    /// block, or the element itself if it hides text, is then open for good.
    fn end_line(&mut self, lower: &[u8]) {
        for f in &mut self.stack {
            if let Frame::Until { opened, .. } = f {
                *opened = None;
            }
        }
        let Some(Frame::Until {
            close,
            starts: true,
            ..
        }) = self.stack.first().copied()
        else {
            return;
        };
        if is_block_close(close)
            && RAW_TAGS[..BLOCK_TAGS]
                .iter()
                .any(|(_, c)| contains(lower, c))
        {
            if self.stack.len() > 1 || holds_text(close) {
                self.doomed = true;
            } else {
                self.stack.clear();
            }
        }
    }

    /// The frame a tag line opens and how much of the line the opener takes up. Only the four
    /// tags and the three kinds of declaration start a block that runs to its own text.
    fn start_of(body: &str, at: usize) -> (Frame, usize) {
        let lower = body.to_ascii_lowercase();
        let opener = |close, skip| {
            let frame = Frame::Until {
                close,
                starts: true,
                opened: Some(at + skip),
                escaped: false,
            };
            (frame, skip)
        };
        let raw = RAW_TAGS[..BLOCK_TAGS].iter().find(|(open, _)| {
            lower
                .strip_prefix(open)
                .is_some_and(|r| r.is_empty() || r.starts_with(is_space) || r.starts_with('>'))
        });
        match raw {
            Some((open, close)) => opener(close, open.len()),
            None if lower.starts_with("<?") => opener("?>", 2),
            None if lower.starts_with("<![cdata[") => opener("]]>", 9),
            None if lower.starts_with("<!") => opener(">", 2),
            None => (Frame::Block, 0),
        }
    }

    /// Follows the stack through the rest of the line from `pos`, left to right.
    fn run(&mut self, scan: &mut Scan, line: &str, mut pos: usize) {
        while !self.doomed {
            match self.stack.last().copied() {
                Some(Frame::Comment { .. }) => match scan.find("-->", pos) {
                    Some(end) => {
                        self.stack.pop();
                        pos = end + 3;
                    }
                    None => {
                        // The block under it ends on this line, leaving the comment open.
                        let below = self.stack.len().checked_sub(2).map(|i| self.stack[i]);
                        if let Some(Frame::Until { close, .. }) = below {
                            self.doomed = scan.find(close, pos).is_some();
                        }
                        return;
                    }
                },
                Some(Frame::Until {
                    close,
                    starts,
                    opened,
                    escaped,
                }) => {
                    let end = self.closer(scan, line, close, pos);
                    if close == SCRIPT_CLOSE {
                        let seg_end = end.unwrap_or(line.len());
                        let now = Self::double_escape(scan, pos, seg_end, escaped);
                        let Some(now) = now else {
                            self.doomed = true;
                            return;
                        };
                        let top = self.stack.len() - 1;
                        self.stack[top] = Frame::Until {
                            close,
                            starts,
                            opened,
                            escaped: now,
                        };
                    }
                    let open = if holds_text(close) {
                        None
                    } else {
                        scan.next_open(pos)
                    };
                    match (open, end) {
                        (Some(o), e) if e.is_none_or(|e| open_at(&o) < e) => {
                            pos = self.push_open(o);
                        }
                        (_, Some(e)) => {
                            self.stack.pop();
                            pos = e + close.len();
                        }
                        _ => return,
                    }
                }
                _ => match scan.next_open(pos) {
                    Some(o) => pos = self.push_open(o),
                    None => return,
                },
            }
        }
    }

    /// Where the top element ends. An element opened in a paragraph ends only on its own line,
    /// and not after a backtick or a backslash, which markdown may have taken for code or an
    /// escape; in an HTML block any closing text counts.
    fn closer(
        &self,
        scan: &mut Scan,
        line: &str,
        close: &'static str,
        pos: usize,
    ) -> Option<usize> {
        let end = scan.find(close, pos)?;
        let Some(Frame::Until { starts, opened, .. }) = self.stack.last() else {
            return Some(end);
        };
        if self.stack.len() > 1 || *starts {
            return Some(end);
        }
        let from = (*opened)?;
        let between = line.as_bytes().get(from..end)?;
        // Markdown may read any of these as code, an escape, a link, other markup or a quote.
        let markup = |b: &u8| matches!(b, b'`' | b'\\' | b'[' | b']' | b'(' | b'<' | b'"' | b'\'');
        (!between.iter().any(markup)).then_some(end)
    }

    /// Whether a script is double escaped after `pos..end`: a comment opened inside it and then
    /// a script tag, after which the first closing tag does not end it. `None` when it is.
    fn double_escape(
        scan: &mut Scan,
        mut pos: usize,
        end: usize,
        mut escaped: bool,
    ) -> Option<bool> {
        loop {
            if !escaped {
                match scan.find("<!--", pos) {
                    Some(o) if o < end => {
                        escaped = true;
                        pos = o + 4;
                    }
                    _ => return Some(false),
                }
            } else {
                let script = scan.tag("<script", pos).filter(|s| *s < end);
                let comment_end = scan.find("-->", pos).filter(|c| *c < end);
                match (script, comment_end) {
                    (Some(s), c) if c.is_none_or(|c| s < c) => return None,
                    (_, Some(c)) => {
                        escaped = false;
                        pos = c + 3;
                    }
                    _ => return Some(true),
                }
            }
        }
    }

    /// Opens what was found and returns where reading goes on.
    fn push_open(&mut self, open: Open) -> usize {
        match open {
            Open::Comment(at) => {
                self.stack.push(Frame::Comment { inline: true });
                at + 4
            }
            Open::Raw { close: "", .. } => {
                self.doomed = true;
                self.stack.len()
            }
            Open::Raw { at, close, len } => {
                self.stack.push(Frame::Until {
                    close,
                    starts: false,
                    opened: Some(at + len),
                    escaped: false,
                });
                at + len
            }
        }
    }
}

fn open_at(o: &Open) -> usize {
    match o {
        Open::Comment(at) | Open::Raw { at, .. } => *at,
    }
}

/// The level of a `#` heading whose indent is already removed.
fn atx_level(body: &str) -> Option<usize> {
    let n = body.bytes().take_while(|b| *b == b'#').count();
    let ends = matches!(body.as_bytes().get(n), None | Some(b' ' | b'\t'));
    ((1..=6).contains(&n) && ends).then_some(n)
}

/// A run of `-` or of `=`, with its indent already removed.
fn is_underline(body: &str) -> bool {
    let run = body.trim_end_matches([' ', '\t']);
    !run.is_empty() && (run.bytes().all(|b| b == b'-') || run.bytes().all(|b| b == b'='))
}

fn find_approval(text: &str) -> Result<Found, TickError> {
    // A lone carriage return ends a line when rendered but not here, so nothing can be told.
    if text.split('\r').skip(1).any(|rest| !rest.starts_with('\n')) {
        return Err(TickError::Missing);
    }
    let mut headings = Headings::default();
    let mut html = Html::default();
    // True from the approval line to the end of its paragraph, which an underline would make
    // a heading.
    let mut approval_paragraph = false;
    let mut found: Option<Found> = None;
    let mut offset = 0;
    let mut fence = Fence::default();
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches('\n').trim_end_matches('\r');
        // A byte order mark would otherwise hide a fence on the first line.
        let seen = line.strip_prefix('\u{feff}').filter(|_| offset == 0);
        let seen = seen.unwrap_or(line);
        // Doubt about any line refuses the document: a second approval line could hide there.
        let fenced = fence.covers(seen).ok_or(TickError::Missing)?;
        if fenced {
            // Neither a heading nor an approval line, and no paragraph runs past it.
            headings.above = Above::Closed;
            approval_paragraph = false;
        } else {
            let hidden = html.covers(seen);
            let before = headings.section;
            let underlined = headings.take(seen);
            // A heading in HTML never enters the section, and may be the end of it.
            if hidden
                && matches!(headings.section, Section::Inside)
                && !matches!(before, Section::Inside)
            {
                headings.section = before;
            }
            if underlined && approval_paragraph {
                return Err(TickError::Missing);
            }
            if matches!(headings.above, Above::Closed) {
                approval_paragraph = false;
            }
            match (approval_state(line), headings.section) {
                (Some(_), Section::Doubtful) => return Err(TickError::Missing),
                (Some(_), Section::Inside) if hidden => return Err(TickError::Missing),
                (Some(_), Section::Inside) if found.is_some() => return Err(TickError::Duplicated),
                (Some(ticked), Section::Inside) => {
                    approval_paragraph = true;
                    found = Some(Found {
                        mark_at: offset + 3,
                        ticked,
                    });
                }
                _ => {}
            }
        }
        offset += raw.len();
    }
    found.ok_or(TickError::Missing)
}

/// Total on any bytes. Changes at most one byte (the space in `[ ]` becomes `x`).
pub fn tick_plan_approved(bytes: &[u8]) -> Result<Ticked, TickError> {
    let text = std::str::from_utf8(bytes).map_err(|_| TickError::NotUtf8)?;
    let found = find_approval(text)?;
    let mut out = bytes.to_vec();
    if !found.ticked {
        out[found.mark_at] = b'x';
    }
    Ok(Ticked {
        bytes: out,
        changed: !found.ticked,
    })
}

/// True only when there is exactly one approval line and it is ticked. This is the flag
/// `derive_gate` takes.
pub fn approval_line_ticked(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|t| find_approval(t).ok())
        .is_some_and(|f| f.ticked)
}

/// 1-based number of the one approval line, so the dialog can name the line it ticks.
pub fn approval_line_number(bytes: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(bytes).ok()?;
    let found = find_approval(text).ok()?;
    Some(
        1 + text.as_bytes()[..found.mark_at]
            .iter()
            .filter(|b| **b == b'\n')
            .count(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const LINE: &str = "- [ ] Plan approved";

    fn doc(body: &str) -> Vec<u8> {
        format!("# T\n\n## Planning gate checklist\n\n{body}\n## Next\n").into_bytes()
    }

    #[test]
    fn the_approval_line_is_named_by_its_one_based_number() {
        // Header, blank, heading, blank, then the line.
        assert_eq!(approval_line_number(&doc(LINE)), Some(5));
        assert_eq!(approval_line_number(&doc("- [x] Plan approved")), Some(5));
        let crlf = b"## Planning gate checklist\r\n- [ ] Plan approved\r\n";
        assert_eq!(approval_line_number(crlf), Some(2));
        assert_eq!(approval_line_number(b"nothing"), None);
        assert_eq!(approval_line_number(&[0xff]), None);
        let two = doc(&format!("{LINE}\n{LINE}"));
        assert_eq!(approval_line_number(&two), None);
    }

    #[test]
    fn ticks_the_single_line() {
        let t = tick_plan_approved(&doc(LINE)).unwrap();
        assert!(t.changed);
        assert_eq!(t.bytes, doc("- [x] Plan approved"));
    }

    #[test]
    fn already_ticked_is_unchanged() {
        for mark in ["x", "X"] {
            let src = doc(&format!("- [{mark}] Plan approved"));
            let t = tick_plan_approved(&src).unwrap();
            assert!(!t.changed);
            assert_eq!(t.bytes, src);
        }
    }

    #[test]
    fn crlf_is_kept() {
        let src = b"## Planning gate checklist\r\n- [ ] Plan approved\r\nend\r\n".to_vec();
        let t = tick_plan_approved(&src).unwrap();
        assert_eq!(
            t.bytes,
            b"## Planning gate checklist\r\n- [x] Plan approved\r\nend\r\n"
        );
    }

    #[test]
    fn line_outside_section_is_missing() {
        let src = format!("{LINE}\n## Planning gate checklist\n- [ ] other\n## Next\n{LINE}\n");
        assert_eq!(tick_plan_approved(src.as_bytes()), Err(TickError::Missing));
    }

    #[test]
    fn two_lines_are_duplicated_even_when_one_is_ticked() {
        let src = doc("- [x] Plan approved\n- [ ] Plan approved\n");
        assert_eq!(tick_plan_approved(&src), Err(TickError::Duplicated));
    }

    #[test]
    fn near_misses_are_not_approval_lines() {
        for l in [
            " - [ ] Plan approved",
            "- [ ] Plan approvedX",
            "- [-] Plan approved",
            "- [ ] plan approved",
            "* [ ] Plan approved",
        ] {
            assert_eq!(tick_plan_approved(&doc(l)), Err(TickError::Missing), "{l}");
        }
        assert!(tick_plan_approved(&doc("- [ ] Plan approved: pending")).is_ok());
    }

    /// Nothing about the line is trusted: not ticked, not reported as ticked, not numbered.
    fn assert_doubtful(body: &str) {
        for l in [LINE, "- [x] Plan approved"] {
            let src = doc(&body.replace("{L}", l));
            assert_eq!(
                tick_plan_approved(&src),
                Err(TickError::Missing),
                "{body:?}"
            );
            assert!(!approval_line_ticked(&src), "{body:?}");
            assert_eq!(approval_line_number(&src), None, "{body:?}");
        }
    }

    fn assert_live(body: &str) {
        let src = doc(&body.replace("{L}", LINE));
        assert!(
            tick_plan_approved(&src).is_ok_and(|t| t.changed),
            "{body:?}"
        );
    }

    /// The bodies that are not doubtful, so one run names every gap at once.
    fn tickable(bodies: &[&str]) -> Vec<String> {
        bodies
            .iter()
            .filter(|body| {
                [LINE, "- [x] Plan approved"].iter().any(|l| {
                    let src = doc(&body.replace("{L}", l));
                    tick_plan_approved(&src) != Err(TickError::Missing)
                        || approval_line_ticked(&src)
                        || approval_line_number(&src).is_some()
                })
            })
            .map(|b| format!("{b:?}"))
            .collect()
    }

    #[test]
    fn a_backslash_in_a_code_span_is_literal_and_does_not_hide_a_tag() {
        let failing = tickable(&[
            "x `\\`<script>`\n\n{L}\n</script>",
            "x `\\`<style>`\n\n{L}\n</style>",
            "x `\\` <!-- `\n\n{L}\n-->",
            "`a\\` <script> `\n\n{L}",
            "`a\\` <iframe> `\n\n{L}",
        ]);
        assert!(failing.is_empty(), "{failing:#?}");
    }

    #[test]
    fn a_backtick_that_markdown_does_not_read_as_a_code_span_opener_hides_nothing() {
        let failing = tickable(&[
            // Inside a tag's attribute.
            "see <a href=\"`\"><script> and ` here\n\n{L}",
            "see <http://a`b><script> and ` here\n\n{L}",
            // Left open by an earlier line of the paragraph.
            "text `a\nb` <script> `c`\n\n{L}\n</script>",
            "text `a\nb` <!-- `c`\n\n{L}\n-->",
            "text `a\nmore\nb` <style> `c`\n\n{L}",
            // A tag, comment or declaration is read to its true end, backticks in it or not.
            "text <a `x>` <script> `y`\n\n{L}",
            "text <a title='> `'> <script> `y`\n\n{L}",
            "x <a `b> `<script>`\n\n{L}",
            "x <a t='>`'> <script> `\n\n{L}",
            "x <!-- > `--> <script> ` -->\n\n{L}",
            "x <a `\n` <script> `\n\n{L}",
            "x <a\n`> <script> `\n\n{L}",
            "x <? `?> <script> ` ?>\n\n{L}",
            "x <![CDATA[ `]]> <script> ` ]]>\n\n{L}",
            "x <!X `> <script> `>\n\n{L}",
            "x <a `b\n`<script>`\n\n{L}",
            "x <!-- a\n`--> <script> ` -->\n\n{L}",
            "x <!-- a\n`--> <style> ` -->\n\n{L}",
            "x <?a\n`?> <script> `\n\n{L}",
            // An autolink's address may start with anything and hold a backtick.
            "x <`a@b.co> <script> `\n\n{L}",
            "<`a@b.co> <script> `\n\n{L}",
            "x <1`@b> <script> `\n\n{L}",
            "x <.`@b> <!-- `\n\n{L}",
            "x <_`@b.c> <style> `\n\n{L}",
            "x <#`@b.c> <iframe> `\n\n{L}",
            "x <1`@b\n` <script> `\n\n{L}",
        ]);
        // Prose with a stray `<` stays readable.
        for body in [
            "a < b `x`\n{L}",
            "x <3 `code`\n{L}",
            "if a<b then `x`\n\n{L}",
        ] {
            assert_live(body);
        }
        assert!(failing.is_empty(), "{failing:#?}");
    }

    #[test]
    fn html_inside_a_container_or_after_other_blocks_is_not_blanked_as_a_paragraph() {
        let failing = tickable(&[
            "> <div> `<script>` x\n\n{L}",
            "- <div> `<script>` x\n\n{L}",
            "* <div> `<script>` x\n\n{L}",
            "1. <div> `<script>` x\n\n{L}",
            "2) <div> `<script>` x\n\n{L}",
            "-\t<div> `<script>` x\n\n{L}",
            "  - <div> `<script>` x\n\n{L}",
            "> - <div> `<script>` x\n\n{L}",
            "> <a>\n> `<script>`\n\n{L}",
            "- <a>\n  `<script>`\n\n{L}",
            "> <!-- a\n> `--> <script> ` -->\n\n{L}",
            "<ul> `<script>` x\n\n{L}",
            "<source> `<script>` x\n\n{L}",
            "    code\n<a>\n`<script>`\n\n{L}",
            "<!-- c -->\n<a>\n`<script>`\n\n{L}",
            "text\n<a>\n`<script>`\n\n{L}",
            "- item\n<a>\n`<script>`\n\n{L}",
        ]);
        assert!(failing.is_empty(), "{failing:#?}");
        // A mention in a code span in a container is still only a mention.
        for body in [
            "- use `<script>` and `<!--` here\n{L}",
            "> quote `<iframe>`\n{L}",
            "1. step `<pre>` and `<xmp>`\n\n{L}",
            "> - nested `<style>`\n{L}",
        ] {
            assert_live(body);
        }
    }

    #[test]
    fn any_whitespace_or_control_character_after_a_tag_still_makes_it_a_tag() {
        let failing = tickable(&[
            "<pre\x0c\n\n{L}",
            "<pre\u{a0}\n\n{L}",
            "<pre\u{feff}\n\n{L}",
            "<script\x0b\n\n{L}\n</script>",
            "<style\u{a0}>\n\n{L}\n</style>",
            "<textarea\u{2003}\n\n{L}\n</textarea>",
            "<div\x0c`<script>`\n\n{L}",
            "<div\u{a0}`<script>` x\n\n{L}",
            "<a>\x0c\n`<script>`\n\n{L}",
            "<a>\u{a0}\n`<script>`\n\n{L}",
            "<a>\u{feff}\n`<script>`\n\n{L}",
            "<a>\u{2003}\n`<script>`\n\n{L}",
            "<x \u{1}> `<script>` x\n\n{L}",
            "<x \u{7f}> `<script>` x\n\n{L}",
        ]);
        assert!(failing.is_empty(), "{failing:#?}");
    }

    #[test]
    fn xmp_holds_text_and_plaintext_never_ends() {
        let failing = tickable(&[
            "text <xmp>\n\n{L}",
            "<xmp>\n\n{L}",
            "<xmp>\n\n{L}\n</xmp>",
            "text <plaintext>\n\n{L}",
            "<plaintext>\n{L}",
            "<plaintext>\n\n{L}\n</plaintext>",
            "text <plaintext\n{L}",
            "<div><plaintext>\n\n{L}",
        ]);
        assert!(failing.is_empty(), "{failing:#?}");
    }

    #[test]
    fn a_closer_after_markup_that_markdown_may_take_is_not_one() {
        let failing = tickable(&[
            "text <script> [x](</script>)\n\n{L}",
            "text <script> ![x](</script>)\n\n{L}",
            "text <script> [x](u \"</script>\")\n\n{L}",
            "text <script> [x](u '</script>')\n\n{L}",
            "text <script> <a title=\"</script>\">\n\n{L}",
            "text <script> <a title='</script>'>\n\n{L}",
            "text <style> [x]: </style>\n\n{L}",
        ]);
        assert!(failing.is_empty(), "{failing:#?}");
    }

    #[test]
    fn a_line_that_starts_with_a_tag_but_no_html_block_is_a_paragraph() {
        let failing = tickable(&[
            "<a>x <script> `</script>`\n\n{L}",
            "<a>x <script> [y](</script>)\n\n{L}",
            "text\n<span> <script> `</script>`\n\n{L}",
            "<span>x <script> \\</script>\n\n{L}",
            "- item\n<b> <script> `</script>`\n\n{L}",
        ]);
        assert!(failing.is_empty(), "{failing:#?}");
        // Neither is a tag after a paragraph an HTML block, nor a tag with text around it.
        for body in [
            "text\n<span>x</span>\n{L}",
            "- item\n<b>x</b>\n{L}",
            "<a>x</a> text `y`\n\n{L}",
        ] {
            assert_live(body);
        }
    }

    #[test]
    fn a_tab_or_deep_indented_heading_or_underline_in_a_list_item_is_doubtful() {
        for body in [
            "- item\n\t# Other\n{L}",
            "-\t# Other\n{L}",
            "*\t## Other\n{L}",
            "+\t---\n{L}",
            "- item\n\t## Other\n{L}",
            "- item\n    # Other\n{L}",
            "- item\n \t# Other\n{L}",
            "- item\n\t---\n{L}",
            "- item\n\t===\n{L}",
            "- item\n    ---\n{L}",
            "- item\n\ttext\n\t---\n{L}",
        ] {
            assert_doubtful(body);
        }
    }

    #[test]
    fn an_approval_line_in_an_html_comment_or_block_is_not_live() {
        for body in [
            "<!--\n{L}\n-->",
            "<!-- note\n{L}\n-->",
            "text <!--\n{L}\n-->",
            "<!-- a --> <!--\n{L}\n-->",
            "<div>\n{L}\n</div>",
            "<details>\n{L}",
            "<pre>\n\n{L}\n</pre>",
            "<script>\n\n{L}\n</script>",
            "<?php\n{L}",
            "<!DOCTYPE x\n{L}",
            "<?x\n\n{L}\n?>",
            "<!X\n\n{L}\n>",
            "<![CDATA[\n\n{L}\n]]>",
            "<pre>\n</prex\n\n{L}\n</pre>",
            "<pre>\n</pre x\n\n{L}\n</pre>",
            "<div>\n<!--\n\n{L}\n-->",
            "<div>\n<!-- a\n-->\n<!--\n\n{L}\n-->",
            "<div>\n<!-- a\n-->\n{L}",
            "<pre><!--\n</pre>\n\n{L}\n-->",
            "<pre>\n</pre><!--\n\n{L}\n-->",
            "<?x\n?><!--\n\n{L}\n-->",
            "<!X\n><!--\n\n{L}\n-->",
            "<pre>\n<!--\n</pre>\n\n{L}\n-->",
            "<pre>\n<!--\n-->\n\n{L}\n</pre>",
            "<![CDATA[\n]]><!--\n\n{L}\n-->",
            "<pre>x</pre><!--\n\n{L}\n-->",
            "<pre>x</pre><script>\n\n{L}\n</script>",
            "<div><script>\n\n{L}\n</script>",
            "text <script>\n\n{L}\n</script>",
            "text <STYLE>\n\n{L}\n</style>",
            "<div><textarea\n\n{L}\n</textarea>",
            "<pre>\n<script>\n</pre>\n\n{L}\n</script>",
            "<div><!--\n\nx -->\n\n{L}",
            "<pre><!--\n</pre>\n\nx --> </pre>\n\n{L}",
            "text <!--\n\nx -->\n\n{L}",
            "<?x > <!--\n?>\n\n{L}\n-->",
            "<![CDATA[ > <!--\n]]>\n\n{L}\n-->",
            "<!X <!--\n>\n\n{L}\n-->",
            // A comment above anything but a block that starts its line ends with the block.
            "<div><pre><!--\n\nx --> </pre>\n\n{L}",
            "<div><pre><!--\n\nx -->\n\n{L}",
            "text <pre><!--\n\nx -->\n\n{L}",
            "<pre><!--\n</script>\n\nx --> </pre>\n\n{L}",
            "<pre><!--\n</style>\n\nx --> </pre>\n\n{L}",
            "<pre><!--\n</textarea>\n\nx --> </pre>\n\n{L}",
            // A script closer that markdown escapes or never shows is not one.
            "text <script> `</script>`\n\n{L}",
            "text <script>\n`</script>`\n\n{L}",
            "<div><script>\n\n\\</script>\n\n{L}",
            "text <script>\n\n    </script>\n\n{L}",
            "<script>\n</pre>\n\n`</script>`\n\n{L}",
            "<style>\n</script>\n\n`</style>`\n\n{L}",
            "text <style> \\</style>\n\n{L}",
            "text <script> a ` b </script>\n\n{L}",
            "text <script>\n</script>\n\n{L}",
            // Browsers ignore the self-closing flag.
            "<script/>\n\n{L}\n</script>",
            "<style/>\n\n{L}\n</style>",
            "text <script/>\n\n{L}",
            "text <style/>\n\n{L}",
            "<div><script/>\n\n{L}",
            "text <script\r>\n\n{L}",
            "text <script\x0c>\n\n{L}",
            // More elements that hold their contents as text.
            "<iframe>\n\n{L}",
            "text <iframe>\n\n{L}",
            "text <noscript>\n\n{L}",
            "<noembed>\n\n{L}",
            "text <noframes>\n\n{L}",
            "text <title>\n\n{L}",
            "<title>\n\n{L}\n</title>",
            // A comment, then a script, inside a script: the first closer does not end it.
            "<script>\n<!-- <script>\n</script>\n\n{L}\n</script>",
            "<script>\n<!--\n<script>\n</script>\n\n{L}\n</script>",
            "<script><!-- <script></script>\n\n{L}\n</script>",
        ] {
            assert_doubtful(body);
        }
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_html_on_the_first_line() {
        for (open, close) in [
            ("<?x", "?>"),
            ("<!X", ">"),
            ("<![CDATA[", "]]>"),
            ("<pre>", "</pre>"),
            ("<div>", ""),
            ("<!--", "-->"),
        ] {
            let src = format!("\u{feff}{open}\n{HEADING}\n{LINE}\n{close}\n");
            assert_eq!(
                tick_plan_approved(src.as_bytes()),
                Err(TickError::Missing),
                "{open}"
            );
        }
        // Without HTML the mark is only a mark.
        let src = format!("\u{feff}# T\n{HEADING}\n{LINE}\n");
        assert!(tick_plan_approved(src.as_bytes()).is_ok_and(|t| t.changed));
    }

    /// Best time of up to six runs, so one slow moment does not count.
    fn best_of(src: &[u8], best: std::time::Duration) -> std::time::Duration {
        let start = std::time::Instant::now();
        let _ = tick_plan_approved(src);
        best.min(start.elapsed())
    }

    /// Linear reading doubles the time when the line doubles. Quadratic reading quadruples it, which
    /// the factor of three and the fixed allowance for noise still tell apart once the time is
    /// above the allowance. Twice the size is also held to a flat limit.
    #[test]
    fn a_very_long_line_of_repeated_openers_is_read_in_linear_time() {
        const HALF: usize = 512 * 1024;
        // Backtick runs of every length from one to sixty, as a pairing that looks for the
        // next run of the same length by scanning would find slowest.
        let runs: String = (1..=60).map(|n| format!("{}x", "`".repeat(n))).collect();
        let units = [
            runs.as_str(),
            "a`",
            "<!---->",
            "<!--",
            "<?x>",
            "<pre></pre>",
            "<!----><prex",
            "<pre><!---->",
            "<script></script>",
            "<!--><pre>",
            "<![CDATA[]]>",
            "<script/>",
            "<iframe></iframe>",
            "`<pre>`",
            "\\<script>",
            "<script><!--",
            "<title>",
        ];
        let allowance = std::time::Duration::from_millis(50);
        for lead in ["", "<pre>", "<div>", "text "] {
            for unit in units {
                let build = |bytes: usize| {
                    doc(&format!(
                        "{lead}{}\n{LINE}",
                        unit.repeat(bytes / unit.len())
                    ))
                };
                let (small, large) = (build(HALF), build(2 * HALF));
                let mut times = (std::time::Duration::MAX, std::time::Duration::MAX);
                for _ in 0..6 {
                    times.0 = best_of(&small, times.0);
                    times.1 = best_of(&large, times.1);
                    if times.1 < 3 * times.0 + allowance {
                        break;
                    }
                }
                assert!(
                    times.1 < 3 * times.0 + allowance,
                    "{lead:?}{unit:?}: {:?} for half the size, {:?} for the whole",
                    times.0,
                    times.1
                );
                assert!(
                    times.1 < std::time::Duration::from_secs(10),
                    "{lead:?}{unit:?}"
                );
            }
        }
    }

    #[test]
    fn a_comment_or_block_that_has_ended_leaves_the_line_live() {
        for body in [
            "<!-- note -->\n{L}",
            "<?x ?>\n{L}",
            "<!X>\n{L}",
            "<![CDATA[ x ]]>\n{L}",
            "<?x\n\n?>\n{L}",
            "<pre>\n\n</pre>\n{L}",
            "<pre>x</pre>\n\n{L}",
            "text <!-- note -->\n\n{L}",
            "<div><!-- note --></div>\n\n{L}",
            "<div>\n<!-- note -->\n\n{L}",
            "text <script>x</script>\n{L}",
            "<pre>\n<!-- c -->\n</pre>\n{L}",
            "<pre><prex>\n</pre>\n{L}",
            "text <scripts>\n\n{L}",
            "text <pre> x\n{L}",
            "see <pre> here\n\n{L}",
            "text `<pre>` and `<!--` and `<script>` and `<iframe>`\n{L}",
            "text `<script>`\n\n{L}",
            "``<!--`` and `<script>`\n\n{L}",
            "text \\<script> x\n{L}",
            "text \\<!-- x\n\n{L}",
            "<script>x</script>\n{L}",
            "<script>\n<!-- a -->\n</script>\n{L}",
            "<script>\n<!--\n</script>\n{L}",
            "<script>\n<!-- a --> <script>\n</script>\n{L}",
            "text <script>x</script> and <style>y</style>\n\n{L}",
            "<pre>\n</script> x\n{L}",
            "<!--\nnote\n-->\n{L}",
            "<div>\n\n{L}",
            "<pre>x</pre>\n{L}",
            "{L}\n<!-- after -->",
        ] {
            assert_live(body);
        }
    }

    #[test]
    fn a_heading_in_html_neither_enters_nor_keeps_the_section() {
        let src = b"<!--\n## Planning gate checklist\n-->\n- [ ] Plan approved\n";
        assert_eq!(tick_plan_approved(src), Err(TickError::Missing));
        // Where it is read as ending the section, the line after is not trusted.
        let src = doc(&format!("<!--\n## Other\n-->\n{LINE}"));
        assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
    }

    #[test]
    fn a_heading_in_a_list_item_or_a_blockquote_is_doubtful() {
        for body in [
            "> ## Other\n{L}",
            "> # Other\n{L}",
            ">## Other\n{L}",
            "> > # Other\n{L}",
            "- ## Other\n{L}",
            "* # Other\n{L}",
            "1. # Other\n{L}",
            "1) ## Other\n{L}",
            "- > # Other\n{L}",
            "> text\n> ---\n{L}",
            "> text\n> ===\n{L}",
        ] {
            assert_doubtful(body);
        }
        // A deeper heading level never ends the section.
        assert_live("> ### Deeper\n{L}");
        assert_live("- ### Deeper\n{L}");
    }

    #[test]
    fn an_underline_after_the_approval_line_is_not_ticked() {
        for body in [
            "{L}\n  ---",
            "{L}\n  ===",
            "{L}\n\t---",
            "{L}\n\t===",
            "{L}\n  text\n  ---",
            "{L}\n  text\n\t===",
        ] {
            assert_doubtful(body);
        }
        // A thematic break after the item, or a paragraph that has ended, is not an underline.
        assert_live("{L}\n---");
        assert_live("{L}\n\n  ---");
        assert_live("{L}\n  text");
    }

    #[test]
    fn invalid_utf8_is_refused() {
        assert_eq!(tick_plan_approved(&[0xff, 0xfe]), Err(TickError::NotUtf8));
    }

    #[test]
    fn ticked_flag_needs_exactly_one_ticked_line() {
        assert!(approval_line_ticked(&doc("- [x] Plan approved")));
        assert!(!approval_line_ticked(&doc(LINE)));
        assert!(!approval_line_ticked(&doc(
            "- [x] Plan approved\n- [x] Plan approved"
        )));
        assert!(!approval_line_ticked(b"\xff"));
    }

    /// One generated checklist line: plain text or an approval line in some state.
    #[derive(Clone, Debug)]
    enum Item {
        Plain(&'static str),
        Approval(char),
    }

    fn item() -> impl Strategy<Value = Item> {
        prop_oneof![
            prop::sample::select(vec!["", "- [x] done", "- [ ] todo", "text"])
                .prop_map(Item::Plain),
            prop::sample::select(vec![' ', 'x', 'X']).prop_map(Item::Approval),
        ]
    }

    /// Decoy approval lines sit before the heading and after the next `##` heading.
    #[derive(Debug)]
    struct Built {
        bytes: Vec<u8>,
        approvals: usize,
        /// Byte range of the first in-section approval line.
        first: Option<(usize, usize)>,
    }

    fn build(items: &[Item], crlf: &[bool], decoys: bool) -> Built {
        let mut out = String::new();
        let mut n = 0;
        let mut first = None;
        let push = |out: &mut String, text: &str, i: usize| {
            out.push_str(text);
            out.push_str(if crlf[i % crlf.len()] { "\r\n" } else { "\n" });
        };
        let mut i = 0;
        if decoys {
            push(&mut out, LINE, i);
            i += 1;
        }
        push(&mut out, HEADING, i);
        for it in items {
            i += 1;
            match it {
                Item::Plain(t) => push(&mut out, t, i),
                Item::Approval(c) => {
                    let start = out.len();
                    push(&mut out, &format!("- [{c}] Plan approved"), i);
                    n += 1;
                    first.get_or_insert((start, out.len()));
                }
            }
        }
        if decoys {
            push(&mut out, "## Next", i + 1);
            push(&mut out, LINE, i + 2);
        }
        Built {
            bytes: out.into_bytes(),
            approvals: n,
            first,
        }
    }

    fn doc_strategy() -> impl Strategy<Value = Built> {
        (
            proptest::collection::vec(item(), 0..8),
            proptest::collection::vec(any::<bool>(), 1..4),
            any::<bool>(),
        )
            .prop_map(|(items, crlf, decoys)| build(&items, &crlf, decoys))
    }

    #[test]
    fn a_fenced_approval_line_or_heading_is_not_live() {
        for src in [
            doc("```\n- [ ] Plan approved\n```"),
            doc("~~~md\n- [x] Plan approved\n~~~"),
            doc("````\n```\n- [ ] Plan approved\n````"),
            doc("```\n~~~\n- [ ] Plan approved\n```"),
            doc("``` \n``` not a closer\n- [ ] Plan approved\n```"),
            doc("   ```\n- [ ] Plan approved\n   ```"),
            doc("```\n- [ ] Plan approved"),
            b"```\n## Planning gate checklist\n- [ ] Plan approved\n```\n".to_vec(),
            "\u{feff}```\n## Planning gate checklist\n- [ ] Plan approved\n```\n"
                .as_bytes()
                .to_vec(),
        ] {
            let shown = String::from_utf8_lossy(&src).into_owned();
            assert_eq!(
                tick_plan_approved(&src),
                Err(TickError::Missing),
                "{shown:?}"
            );
            assert!(!approval_line_ticked(&src), "{shown:?}");
            assert_eq!(approval_line_number(&src), None, "{shown:?}");
        }
    }

    /// An indented fence may belong to a list item, which ends at the next unindented line. The
    /// unindented fence after it is then an opener, not its closer.
    #[test]
    fn an_indented_fence_cannot_turn_a_fenced_line_live() {
        let src = doc("- item\n  ```\n```\n- [ ] Plan approved\n```");
        assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
    }

    /// A list item's fence ends at the next unindented line, so these render the last line as
    /// code (first) or under another heading (second).
    #[test]
    fn a_list_item_fence_that_cannot_be_placed_refuses_the_document() {
        for body in [
            "- item\n  ```\nX\n  ```\n- [ ] Plan approved",
            "- item\n  ```\n## Other\n- x\n  ```\n- [ ] Plan approved",
        ] {
            let src = format!("## Planning gate checklist\n{body}\n").into_bytes();
            assert_eq!(
                tick_plan_approved(&src),
                Err(TickError::Missing),
                "{body:?}"
            );
            assert!(!approval_line_ticked(&src), "{body:?}");
            assert_eq!(approval_line_number(&src), None, "{body:?}");
        }
    }

    #[test]
    fn a_lone_carriage_return_refuses_the_document() {
        for src in [
            doc("text\r```\n- [ ] Plan approved"),
            doc("text\r## Other\n- [ ] Plan approved"),
            doc("- [ ] Plan approved\r\r\nmore"),
            b"## Planning gate checklist\n- [ ] Plan approved\ntail\r".to_vec(),
        ] {
            assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
            assert!(!approval_line_ticked(&src));
        }
    }

    #[test]
    fn every_rendered_heading_ends_the_section() {
        for body in [
            " ## Other",
            "   # Other",
            "##\tOther",
            "##",
            "Other\n---",
            "Other\n===",
            "Other\n  -  ",
            "two\nlines\n---",
            "- item\n  ---",
            "- item\nlazy\n---",
        ] {
            let src = doc(&format!("{body}\n- [ ] Plan approved"));
            assert_eq!(
                tick_plan_approved(&src),
                Err(TickError::Missing),
                "{body:?}"
            );
        }
        // Which of two lines is meant cannot be told if the heading may sit in a list item.
        let two = doc("- [ ] Plan approved\n  ## Other\n- [ ] Plan approved");
        assert_eq!(tick_plan_approved(&two), Err(TickError::Missing));
    }

    #[test]
    fn lists_tables_rules_and_subheadings_still_tick() {
        for body in [
            "---\n- [ ] Plan approved",
            "text\n\n---\n- [ ] Plan approved",
            "- [x] done\n- [ ] todo\n---\n- [ ] Plan approved",
            "| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n\n- [ ] Plan approved",
            "### Sub\n---\n- [ ] Plan approved",
            "```\ncode\n```\n---\n- [ ] Plan approved",
            "text\n***\n- [ ] Plan approved",
            "    ## code\n#hashtag\n####### seven\n- [ ] Plan approved",
            "- [ ] Plan approved\n---\ntext\n---",
        ] {
            let t = tick_plan_approved(&doc(body));
            assert!(t.is_ok_and(|t| t.changed), "{body:?}");
        }
    }

    #[test]
    fn lines_around_a_closed_fence_stay_live() {
        for body in [
            "```\n## Next\n```\n- [ ] Plan approved",
            "```\n- [ ] Plan approved\n````\n- [ ] Plan approved",
            "```\ncode\n  ```\n- [ ] Plan approved",
            "- item\n  ```\n  code\n  ```\n- [ ] Plan approved",
            "``` a`b\n- [ ] Plan approved",
            "    ```\n- [ ] Plan approved",
            "``\n- [ ] Plan approved",
        ] {
            let src = doc(body);
            let t = tick_plan_approved(&src);
            assert!(t.is_ok_and(|t| t.changed), "{body:?}");
        }
    }

    /// A fenced block built so that, by construction, only its last line can close it.
    #[derive(Clone, Debug)]
    struct Block {
        mark: char,
        len: usize,
        indent: usize,
        inner: Vec<Inner>,
    }

    #[derive(Clone, Debug)]
    enum Inner {
        Approval(char),
        Heading(bool),
        /// A fence of the other character.
        Other,
        /// The same character, too short to close.
        Short,
        /// The same character followed by text, so not a closer.
        Info,
        /// Indented as deep as the fence.
        Code,
    }

    #[derive(Clone, Debug)]
    enum Part {
        Plain(&'static str),
        Heading(bool),
        Approval(char),
        Fenced(Block),
        /// A fence inside a list item.
        ListFence(Block),
    }

    fn mark_char() -> impl Strategy<Value = char> {
        prop::sample::select(vec![' ', 'x', 'X'])
    }

    fn block() -> impl Strategy<Value = Block> {
        let inner = prop_oneof![
            mark_char().prop_map(Inner::Approval),
            any::<bool>().prop_map(Inner::Heading),
            Just(Inner::Other),
            Just(Inner::Short),
            Just(Inner::Info),
            Just(Inner::Code),
        ];
        (
            prop::sample::select(vec!['`', '~']),
            3usize..6,
            prop_oneof![Just(0usize), 1usize..4],
            proptest::collection::vec(inner, 0..6),
        )
            .prop_map(|(mark, len, indent, inner)| Block {
                mark,
                len,
                indent,
                inner,
            })
    }

    fn part() -> impl Strategy<Value = Part> {
        prop_oneof![
            prop::sample::select(vec!["", "- [ ] todo", "text", "``", "    ```"])
                .prop_map(Part::Plain),
            any::<bool>().prop_map(Part::Heading),
            mark_char().prop_map(Part::Approval),
            block().prop_map(Part::Fenced),
            (block(), 2usize..4).prop_map(|(b, indent)| Part::ListFence(Block { indent, ..b })),
        ]
    }

    fn heading(checklist: bool) -> &'static str {
        if checklist {
            HEADING
        } else {
            "## Next"
        }
    }

    fn block_lines(b: &Block, closed: bool) -> Vec<String> {
        let pad = " ".repeat(b.indent);
        let run = |c: char, n: usize| format!("{pad}{}", String::from(c).repeat(n));
        let other = if b.mark == '`' { '~' } else { '`' };
        let mut out = vec![run(b.mark, b.len)];
        out.extend(b.inner.iter().map(|i| match i {
            Inner::Approval(c) => format!("- [{c}] Plan approved"),
            Inner::Heading(h) => heading(*h).to_string(),
            Inner::Other => run(other, b.len),
            Inner::Short => run(b.mark, b.len - 1),
            Inner::Info => format!("{} text", run(b.mark, b.len)),
            Inner::Code => format!("{pad}code"),
        }));
        if closed {
            out.push(run(b.mark, b.len));
        }
        out
    }

    /// True when an indented fence holds an unindented line, so it cannot be told whether the
    /// fence belongs to a list item that has ended there.
    fn unplaceable(b: &Block) -> bool {
        b.indent > 0
            && b.inner
                .iter()
                .any(|i| matches!(i, Inner::Approval(_) | Inner::Heading(_)))
    }

    /// The reference model: a fenced block is skipped whole, whatever it holds. `open` is a
    /// block left unclosed, which swallows everything after it. The flag is true when the
    /// whole document must be refused.
    fn build_fenced(parts: &[Part], open: &Option<Block>, tail: char, eol: &str) -> (Built, bool) {
        let mut out = String::new();
        let (mut live, mut first, mut in_section) = (0, None, true);
        let mut refused = false;
        let push = |out: &mut String, line: &str| {
            out.push_str(line);
            out.push_str(eol);
        };
        push(&mut out, HEADING);
        for p in parts {
            match p {
                Part::Plain(t) => push(&mut out, t),
                Part::Heading(h) => {
                    in_section = *h;
                    push(&mut out, heading(*h));
                }
                Part::Approval(c) => {
                    let start = out.len();
                    push(&mut out, &format!("- [{c}] Plan approved"));
                    if in_section {
                        live += 1;
                        first.get_or_insert((start, out.len()));
                    }
                }
                Part::Fenced(b) | Part::ListFence(b) => {
                    if matches!(p, Part::ListFence(_)) {
                        push(&mut out, "- item");
                    }
                    refused |= unplaceable(b);
                    block_lines(b, true).iter().for_each(|l| push(&mut out, l));
                }
            }
        }
        if let Some(b) = open {
            // The unindented heading below is such a line for an indented fence.
            refused |= b.indent > 0;
            block_lines(b, false).iter().for_each(|l| push(&mut out, l));
            push(&mut out, HEADING);
            push(&mut out, &format!("- [{tail}] Plan approved"));
        }
        let built = Built {
            bytes: out.into_bytes(),
            approvals: live,
            first,
        };
        (built, refused)
    }

    fn fenced_doc() -> impl Strategy<Value = (Built, bool)> {
        (
            proptest::collection::vec(part(), 0..8),
            proptest::option::of(block()),
            mark_char(),
            prop::sample::select(vec!["\n", "\r\n"]),
        )
            .prop_map(|(parts, open, tail, eol)| build_fenced(&parts, &open, tail, eol))
    }

    /// Lines in any order, with no structure promised.
    fn soup() -> impl Strategy<Value = Vec<u8>> {
        let line = prop::sample::select(vec![
            "```",
            "````",
            "~~~",
            "  ```",
            "   ~~~",
            "``` x",
            "    ```",
            "- item",
            "  code",
            "---",
            "===",
            "  ## Other",
            "a\rb",
            HEADING,
            "## Next",
            LINE,
            "- [x] Plan approved",
            "text",
            "",
        ]);
        proptest::collection::vec(line, 0..14).prop_map(|l| l.join("\n").into_bytes())
    }

    // The default config, so `PROPTEST_CASES` can raise the count.
    proptest! {
        #[test]
        fn only_lines_outside_every_fence_are_live((b, refused) in fenced_doc()) {
            let got = tick_plan_approved(&b.bytes);
            if refused {
                // A second live line seen before the doubtful one is reported first.
                prop_assert!(got.is_err());
                prop_assert!(!approval_line_ticked(&b.bytes));
                prop_assert_eq!(approval_line_number(&b.bytes), None);
                return Ok(());
            }
            match b.approvals {
                0 => prop_assert_eq!(got, Err(TickError::Missing)),
                1 => {
                    let t = got.expect("one live line ticks");
                    let (s, e) = b.first.expect("a live line");
                    prop_assert_eq!(t.bytes.len(), b.bytes.len());
                    let diffs: Vec<usize> =
                        (0..b.bytes.len()).filter(|&i| b.bytes[i] != t.bytes[i]).collect();
                    prop_assert_eq!(diffs.len(), usize::from(t.changed));
                    prop_assert!(diffs.iter().all(|&i| s <= i && i < e && t.bytes[i] == b'x'));
                    let line = 1 + b.bytes[..s].iter().filter(|c| **c == b'\n').count();
                    prop_assert_eq!(approval_line_number(&b.bytes), Some(line));
                }
                _ => prop_assert_eq!(got, Err(TickError::Duplicated)),
            }
        }

        #[test]
        fn a_less_indented_line_in_an_indented_fence_refuses_the_document(
            ticks_without_it in any::<bool>(),
            before in proptest::collection::vec(
                prop::sample::select(vec!["", "text", "- item", "  code"]), 0..4),
            indent in 1usize..4,
            fence in prop::sample::select(vec!["```", "~~~~"]),
            inside in proptest::collection::vec(
                (0usize..3, prop::sample::select(vec!["", "code", LINE, "## x"])), 0..4),
            shallower in any::<prop::sample::Index>(),
            line in prop::sample::select(
                vec!["X", LINE, HEADING, "## Other", "- x", "```", "~~~~"]),
            after in soup(),
        ) {
            let mut doc = vec![HEADING.to_string()];
            if ticks_without_it {
                doc.push(LINE.to_string());
            }
            doc.extend(before.iter().map(ToString::to_string));
            doc.push(format!("{}{fence}", " ".repeat(indent)));
            doc.extend(inside.iter().map(|(d, t)| format!("{}{t}", " ".repeat(indent + d))));
            doc.push(format!("{}{line}", " ".repeat(shallower.index(indent))));
            let mut src = (doc.join("\n") + "\n").into_bytes();
            src.extend(after);
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
            prop_assert!(!approval_line_ticked(&src));
        }

        #[test]
        fn a_lone_carriage_return_anywhere_refuses(
            (b, _) in fenced_doc(),
            at in any::<prop::sample::Index>(),
        ) {
            let mut src = b.bytes;
            let at = at.index(src.len() + 1);
            src.splice(at..at, *b"\rz");
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
        }

        #[test]
        fn no_line_under_another_heading_is_ticked(
            first in any::<bool>(),
            indent in 0usize..4,
            form in prop_oneof![
                (1usize..3, prop::sample::select(vec![" Other", "\tOther", ""]))
                    .prop_map(|(n, t)| (None, format!("{}{t}", "#".repeat(n)))),
                (prop::sample::select(vec!['-', '=']), 1usize..5, "[a-z]{1,6}")
                    .prop_map(|(c, n, p)| (Some(p), String::from(c).repeat(n))),
            ],
            trail in prop::sample::select(vec!["", " ", "\t"]),
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let (paragraph, heading) = form;
            let mut lines = vec![HEADING.to_string()];
            if first {
                lines.push(LINE.to_string());
                lines.push(String::new());
            }
            let atx = paragraph.is_none();
            lines.extend(paragraph);
            lines.push(format!("{}{heading}{trail}", " ".repeat(indent)));
            lines.push(LINE.to_string());
            let src = (lines.join(eol) + eol).into_bytes();
            let got = tick_plan_approved(&src);
            // An unindented ATX heading is certain, so a line before it is still the one.
            if first && atx && indent == 0 {
                let ticked = got.expect("the first line ticks").bytes;
                let at = (0..src.len()).find(|&i| src[i] != ticked[i]).expect("one change");
                prop_assert_eq!(at, HEADING.len() + eol.len() + 3);
            } else {
                prop_assert_eq!(got, Err(TickError::Missing));
            }
        }

        #[test]
        fn a_rule_that_is_not_an_underline_keeps_the_line_live(
            above in prop::sample::select(
                vec!["", "- item", "- [x] done", "* item", "+ item", "### Sub", "```\n```"]),
            dashes in 1usize..6,
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let rule = "-".repeat(dashes);
            let lines = [HEADING, above, rule.as_str(), LINE];
            let src = (lines.join("\n").replace('\n', eol) + eol).into_bytes();
            prop_assert!(tick_plan_approved(&src).is_ok_and(|t| t.changed));
        }

        #[test]
        fn a_comment_opened_around_a_closer_hides_the_lines_after_it(
            pair in prop::sample::select(vec![
                ("<pre>", "</pre><!--"),
                ("<pre><!--", "</pre>"),
                ("<pre>", "<!-- x </pre> <!--"),
                ("<pre>x</pre><!--", ""),
                ("<?x", "?><!--"),
                ("<!X", "><!--"),
                ("<![CDATA[", "]]><!--"),
                ("<div><!--", ""),
                ("<pre>x</pre><script>", ""),
                ("<div><script>", ""),
                ("text <style>", ""),
                ("<?x > <!--", "?>"),
                ("<![CDATA[ > <!--", "]]>"),
            ]),
            blanks in 0usize..3,
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let mut lines = vec![HEADING.to_string(), pair.0.to_string()];
            lines.extend((!pair.1.is_empty()).then(|| pair.1.to_string()));
            lines.extend(std::iter::repeat_n(String::new(), blanks));
            lines.extend([LINE.to_string(), "-->".to_string()]);
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
        }

        #[test]
        fn a_tag_in_a_code_span_or_after_a_backslash_never_hides_the_line(
            tag in prop::sample::select(vec![
                "<!--", "<script>", "<style>", "<pre>", "<iframe>", "<title>", "<script/>",
                "<textarea>", "<noscript>", "<!-- x",
            ]),
            quoting in 0usize..4,
            ticks in 1usize..4,
            blank in any::<bool>(),
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let fence = "`".repeat(ticks);
            let mention = match quoting {
                0 => format!("see {fence} {tag} {fence} here"),
                1 => format!("see \\{tag} here"),
                2 => format!("{fence} {tag} {fence}"),
                _ => format!("so {fence}{fence}{tag}{fence}{fence} and {fence}x{fence}"),
            };
            let mut lines = vec![HEADING.to_string(), mention];
            lines.extend(blank.then(String::new));
            lines.push(LINE.to_string());
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert!(tick_plan_approved(&src).is_ok_and(|t| t.changed));
        }

        #[test]
        fn a_raw_text_tag_in_a_paragraph_hides_every_line_after_it(
            name in prop::sample::select(vec![
                "script", "style", "textarea", "iframe", "noscript", "noembed", "noframes",
                "title", "SCRIPT", "Style", "xmp", "plaintext",
            ]),
            end in prop::sample::select(vec![">", " >", "/>", " x=1>", "\t>", "\x0c>", ""]),
            lead in prop::sample::select(
                vec!["text ", "a b ", "- item ", "> quote ", "x `\\` ", "`a` ", "\\\\ "]),
            trail in prop::sample::select(vec!["", " `", " `x`", " \\`"]),
            blanks in 0usize..3,
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let mut lines = vec![HEADING.to_string(), format!("{lead}<{name}{end}{trail}")];
            lines.extend(std::iter::repeat_n(String::new(), blanks));
            lines.extend([LINE.to_string(), format!("</{name}>")]);
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
        }

        #[test]
        fn a_code_span_in_an_html_block_in_a_container_hides_nothing(
            prefix in prop::sample::select(vec![
                "", "> ", ">", "- ", "* ", "+ ", "1. ", "12) ", "  - ", "> - ", "-\t", ">  ",
                "> > ", "   * ",
            ]),
            block in prop::sample::select(vec![
                "<div>", "<ul>", "<p>", "<table>", "<section id=a>", "<iframe>", "<details>",
                "</div>", "<source>", "<li>",
            ]),
            raw in prop::sample::select(vec!["<script>", "<style>", "<!--", "<textarea>", "<xmp>"]),
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let lines = [
                HEADING.to_string(),
                format!("{prefix}{block} `{raw}` x"),
                String::new(),
                LINE.to_string(),
            ];
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
        }

        #[test]
        fn a_backtick_in_a_tag_or_comment_stops_a_paragraph_being_blanked(
            stretch in prop::sample::select(vec![
                "<a `x>", "<a t='>`'>", "<a t=\"> `\">", "<!-- `-->", "<!-- > `-->", "<? `?>",
                "<![CDATA[ `]]>", "<!X `>", "<a `", "<!-- `", "<a t='`", "</a `>", "<1`@b>", "<.`@b>",
                "<_`@b.c>", "<`a@b.co>", "<#`@b>", "<~`@b",
            ]),
            raw in prop::sample::select(vec!["<script>", "<style>", "<xmp>", "<iframe>"]),
            lead in prop::sample::select(vec!["x ", "- x ", "> x ", "1. x "]),
            split in any::<bool>(),
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let first = format!("{lead}{stretch}");
            let second = format!("{raw} `");
            let mut lines = vec![HEADING.to_string()];
            if split {
                lines.extend([first, format!("`{raw} `")]);
            } else {
                lines.push(format!("{first} {second}"));
            }
            lines.extend([String::new(), LINE.to_string()]);
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
        }

        #[test]
        fn a_line_in_open_html_is_never_ticked(
            open in prop::sample::select(vec![
                "<!--", "<!-- note", "text <!--", "<div>", "<details>", "</div>", "<?x",
                "<pre>", "<script src=a>", "<style>", "<textarea>", "<![CDATA[", "<!X",
            ]),
            filler in prop::collection::vec("[a-z ]{0,6}", 0..3),
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let raw = [
                "<pre>", "<script src=a>", "<style>", "<textarea>", "<?x", "<![CDATA[", "<!X",
            ]
            .contains(&open);
            let mut lines = vec![HEADING.to_string(), open.to_string()];
            // Raw text runs through blank lines; the other blocks end at one.
            lines.extend(filler.into_iter().filter(|f| raw || !f.trim().is_empty()));
            lines.push(LINE.to_string());
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
        }

        #[test]
        fn a_heading_in_a_nested_block_makes_the_line_after_it_doubtful(
            prefix in prop::sample::select(
                vec!["> ", ">", "> > ", "- ", "* ", "+ ", "-\t", "*\t", "+\t", "1. ", "12) ", "\t", "  \t", "    ", "  ", " "]),
            text in prop::sample::select(vec!["# Other", "## Other", "#", "##\tOther"]),
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let lines = [HEADING, "- item", &format!("{prefix}{text}"), LINE];
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
        }

        #[test]
        fn an_underline_under_the_approval_paragraph_refuses_it(
            lead in prop::sample::select(vec![" ", "  ", "   ", "\t", "    "]),
            run in prop::sample::select(vec!["-", "--", "---", "=", "===", "======"]),
            text in prop::option::of("[a-z]{1,6}"),
            mark in prop::sample::select(vec![' ', 'x']),
            eol in prop::sample::select(vec!["\n", "\r\n"]),
        ) {
            let approval = format!("- [{mark}] Plan approved");
            let mut lines = vec![HEADING.to_string(), approval];
            lines.extend(text.map(|t| format!("{lead}{t}")));
            lines.push(format!("{lead}{run}"));
            let src = (lines.join(eol) + eol).into_bytes();
            prop_assert_eq!(tick_plan_approved(&src), Err(TickError::Missing));
            prop_assert!(!approval_line_ticked(&src));
        }

        #[test]
        fn any_mix_of_fences_changes_at_most_one_byte(src in soup()) {
            let Ok(t) = tick_plan_approved(&src) else {
                prop_assert!(!approval_line_ticked(&src));
                return Ok(());
            };
            prop_assert_eq!(t.bytes.len(), src.len());
            let diffs: Vec<usize> = (0..src.len()).filter(|&i| src[i] != t.bytes[i]).collect();
            prop_assert_eq!(diffs.len(), usize::from(t.changed));
            if let Some(&i) = diffs.first() {
                prop_assert_eq!((src[i - 1], src[i], t.bytes[i], src[i + 1]), (b'[', b' ', b'x', b']'));
            }
            let again = tick_plan_approved(&t.bytes).expect("still one live line");
            prop_assert!(!again.changed);
            prop_assert_eq!(again.bytes, t.bytes);
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn total_on_any_bytes_and_idempotent(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
            if let Ok(first) = tick_plan_approved(&bytes) {
                let again = tick_plan_approved(&first.bytes).unwrap();
                prop_assert!(!again.changed);
                prop_assert_eq!(again.bytes, first.bytes);
            }
        }

        #[test]
        fn idempotent_on_generated_docs(b in doc_strategy()) {
            if let Ok(first) = tick_plan_approved(&b.bytes) {
                let again = tick_plan_approved(&first.bytes).unwrap();
                prop_assert_eq!(again, Ticked { bytes: first.bytes, changed: false });
            }
        }

        #[test]
        fn one_byte_changes_inside_the_approval_line(b in doc_strategy()) {
            let Ok(t) = tick_plan_approved(&b.bytes) else { return Ok(()); };
            prop_assert_eq!(t.bytes.len(), b.bytes.len());
            let diffs: Vec<usize> = (0..b.bytes.len()).filter(|&i| b.bytes[i] != t.bytes[i]).collect();
            prop_assert_eq!(diffs.len(), usize::from(t.changed));
            if let Some(&i) = diffs.first() {
                let (s, e) = b.first.unwrap();
                prop_assert!(s <= i && i < e);
                prop_assert_eq!((b.bytes[i - 1], b.bytes[i], b.bytes[i + 1]), (b'[', b' ', b']'));
                prop_assert_eq!(t.bytes[i], b'x');
            }
        }

        #[test]
        fn missing_and_duplicated_match_the_line_count(b in doc_strategy()) {
            let got = tick_plan_approved(&b.bytes);
            match b.approvals {
                0 => prop_assert_eq!(got, Err(TickError::Missing)),
                1 => prop_assert!(got.is_ok()),
                _ => prop_assert_eq!(got, Err(TickError::Duplicated)),
            }
        }
    }
}
