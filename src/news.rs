//! Clone Hero's news, from the feed the official launcher reads: `clonehero.net/json/news-full.json`
//! (`{"news": [{name, date, excerpt, content, url}]}`, newest first; `content` is HTML). It's
//! fetched once when the News tab opens, and again only on Reload.
//!
//! Posts are HTML from the site. They're turned into a few simple blocks to draw: headings,
//! paragraphs, list items and rules, made of text spans (bold, italic, code, struck out, links).
//! Pictures, videos and embeds aren't downloaded: a picture shows as its description, and a post
//! with a video says so; the post's page on clonehero.net has them.

use serde::Deserialize;

const FEED: &str = "https://clonehero.net/json/news-full.json";
const SITE: &str = "https://clonehero.net";

#[derive(Debug, Clone)]
pub struct Post {
    pub title: String,
    /// "2026-12-10".
    pub date: String,
    pub url: String,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    /// A list item, nested `depth` lists deep (1 for a top-level list).
    Item(u8, Vec<Span>),
    Rule,
    /// Something not drawn here (a picture's description, a video), in quiet text.
    Note(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
}

#[derive(Deserialize)]
struct Feed {
    news: Vec<RawPost>,
}

#[derive(Deserialize)]
struct RawPost {
    #[serde(default)]
    name: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    url: String,
}

pub async fn load() -> Result<Vec<Post>, String> {
    let r = crate::releases::API.get(FEED).send().await.map_err(|e| format!("Couldn't reach clonehero.net: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("clonehero.net answered {} for the news", r.status()));
    }
    let feed: Feed = r.json().await.map_err(|e| format!("Couldn't read the news: {e}"))?;
    Ok(feed
        .news
        .into_iter()
        .map(|p| Post { title: decode(&p.name).trim().to_string(), date: p.date, url: absolute(&p.url).unwrap_or_else(|| SITE.into()), blocks: blocks(&p.content) })
        .collect())
}

/// A link from a post as a full https address; `None` for anything that isn't a web page.
fn absolute(href: &str) -> Option<String> {
    let h = href.trim();
    if h.starts_with("https://") || h.starts_with("http://") {
        Some(h.to_string())
    } else if h.starts_with("//") {
        Some(format!("https:{h}"))
    } else if h.starts_with('/') {
        Some(format!("{SITE}{h}"))
    } else {
        None // mailto:, javascript:, #anchors…
    }
}

/// `&amp;`, `&#8217;`, `&nbsp;` and the like.
fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "rdquo" => Some('”'),
            "ldquo" => Some('“'),
            "copy" => Some('©'),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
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

/// An attribute's value from a tag's inside (`a href="…" class=x`).
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = tag[at + name.len()..].trim_start();
        if before_ok && let Some(v) = rest.strip_prefix('=') {
            let v = v.trim_start();
            let value = match v.chars().next() {
                Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or(""),
                _ => v.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or(""),
            };
            return Some(decode(value));
        }
        from = at + name.len();
    }
    None
}

/// A post's HTML as blocks to draw.
pub fn blocks(html: &str) -> Vec<Block> {
    let mut b = Builder::default();
    let mut rest = html;
    while !rest.is_empty() {
        match rest.find('<') {
            Some(0) => {
                if let Some(after) = rest.strip_prefix("<!--") {
                    rest = after.find("-->").map_or("", |e| &after[e + 3..]);
                    continue;
                }
                let Some(end) = rest.find('>') else {
                    b.text(&decode(rest));
                    break;
                };
                b.tag(&rest[1..end]);
                rest = &rest[end + 1..];
            }
            Some(i) => {
                b.text(&decode(&rest[..i]));
                rest = &rest[i..];
            }
            None => {
                b.text(&decode(rest));
                break;
            }
        }
    }
    b.flush();
    // A video or embed is mentioned once, at the end.
    if b.has_video {
        b.out.push(Block::Note("This post has a video: open it on clonehero.net to watch.".into()));
    }
    b.out
}

#[derive(Default)]
struct Builder {
    out: Vec<Block>,
    spans: Vec<Span>,
    /// What the text being added is: the open inline tags.
    bold: u32,
    italic: u32,
    code: u32,
    strike: u32,
    link: Vec<Option<String>>,
    /// Open lists.
    lists: u8,
    /// The block the current spans will become.
    kind: Kind,
    /// Inside <script>, <style>, <iframe>, <video>: text there isn't shown.
    hidden: u32,
    has_video: bool,
    /// Table cells of the current row.
    in_cell: bool,
    row_started: bool,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Kind {
    #[default]
    Paragraph,
    Heading(u8),
    Item(u8),
}

impl Builder {
    fn text(&mut self, t: &str) {
        if self.hidden > 0 {
            return;
        }
        // HTML whitespace: runs of spaces and newlines are one space.
        let mut s = String::with_capacity(t.len());
        let mut space = false;
        for c in t.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                space = true;
            } else {
                if space {
                    s.push(' ');
                }
                space = false;
                s.push(if c == '\u{a0}' { ' ' } else { c });
            }
        }
        if space {
            s.push(' ');
        }
        if s.is_empty() || (s == " " && self.spans.is_empty()) {
            return;
        }
        if self.spans.is_empty() {
            s = s.trim_start().to_string();
        }
        let span = Span {
            text: s,
            bold: self.bold > 0,
            italic: self.italic > 0,
            code: self.code > 0,
            strike: self.strike > 0,
            link: self.link.iter().rev().find_map(|l| l.clone()),
        };
        match self.spans.last_mut() {
            Some(l) if (l.bold, l.italic, l.code, l.strike, &l.link) == (span.bold, span.italic, span.code, span.strike, &span.link) => l.text.push_str(&span.text),
            _ => self.spans.push(span),
        }
    }

    /// Ends the current block, if it has any text.
    fn flush(&mut self) {
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(last) = spans.last_mut() {
            let t = last.text.trim_end().to_string();
            last.text = t;
        }
        spans.retain(|s| !s.text.is_empty());
        if !spans.is_empty() {
            self.out.push(match self.kind {
                Kind::Paragraph => Block::Paragraph(spans),
                Kind::Heading(n) => Block::Heading(n, spans),
                Kind::Item(d) => Block::Item(d, spans),
            });
        }
        self.kind = if self.lists > 0 { Kind::Item(self.lists) } else { Kind::Paragraph };
    }

    fn tag(&mut self, inside: &str) {
        let inside = inside.trim();
        let closing = inside.starts_with('/');
        let name: String = inside.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let one = |c: bool, n: &mut u32| {
            if c {
                *n = n.saturating_sub(1)
            } else {
                *n += 1
            }
        };
        match name.as_str() {
            "script" | "style" | "iframe" | "video" | "audio" | "object" => {
                if matches!(name.as_str(), "iframe" | "video") {
                    self.has_video = true;
                }
                one(closing, &mut self.hidden);
            }
            "b" | "strong" => one(closing, &mut self.bold),
            "i" | "em" => one(closing, &mut self.italic),
            "code" | "kbd" | "tt" => one(closing, &mut self.code),
            "del" | "s" | "strike" => one(closing, &mut self.strike),
            "a" => {
                if closing {
                    self.link.pop();
                } else {
                    self.link.push(attr(inside, "href").and_then(|h| absolute(&h)));
                }
            }
            "br" => self.text("\n"),
            "p" | "div" | "center" | "blockquote" | "pre" | "section" | "header" | "footer" | "figure" | "figcaption" | "table" | "thead" | "tbody" => self.flush(),
            "tr" => {
                self.flush();
                self.row_started = !closing;
            }
            "td" | "th" => {
                if closing {
                    self.in_cell = false;
                } else {
                    if self.row_started && !self.spans.is_empty() {
                        self.spans.push(Span { text: " · ".into(), ..Default::default() });
                    }
                    self.in_cell = true;
                }
                if name == "th" {
                    one(closing, &mut self.bold);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                if !closing {
                    self.kind = Kind::Heading(name[1..].parse().unwrap_or(2));
                }
            }
            "ul" | "ol" => {
                self.flush();
                self.lists = if closing { self.lists.saturating_sub(1) } else { self.lists.saturating_add(1) };
                self.kind = if self.lists > 0 { Kind::Item(self.lists) } else { Kind::Paragraph };
            }
            "li" => {
                self.flush();
                self.kind = Kind::Item(self.lists.max(1));
            }
            "hr" => {
                self.flush();
                self.out.push(Block::Rule);
            }
            "img" if !closing && self.hidden == 0 => {
                let alt = attr(inside, "alt").unwrap_or_default();
                let alt = alt.trim();
                if !alt.is_empty() {
                    self.flush();
                    self.out.push(Block::Note(format!("Picture: {alt}")));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(decode("Rock &amp; Roll &#8217;n&#x27; &nbsp;&lt;3 &bogus; &"), "Rock & Roll ’n'  <3 &bogus; &");
        assert_eq!(decode("&ldquo;Hi&rdquo;"), "“Hi”");
    }

    #[test]
    fn turns_a_post_into_blocks() {
        let html = r#"<p>Clone Hero V1.1 fourth hotfix is <strong>here</strong>!</p>

<ul>
  <li>Fixed <em>Stage Tour</em> drums.</li>
  <li>Added Santroller 2:
    <ul><li>Linux</li></ul>
  </li>
</ul>
<!-- a comment -->
<h2>Downloads</h2>
<p>Get it on <a href="https://testflight.apple.com/join/X">TestFlight</a> or <a href="/releases/">the site</a>.</p>
<img alt="Leaderboards logo" src="/x.png" /><img alt="" src="/y.png">
<hr>
<table><tr><th>OS</th><th>File</th></tr><tr><td>Windows</td><td><code>x64.zip</code></td></tr></table>
<iframe src="https://youtube.com/embed/x"></iframe>"#;
        let b = blocks(html);
        let texts: Vec<String> = b
            .iter()
            .map(|b| match b {
                Block::Heading(n, s) => format!("H{n} {}", plain(s)),
                Block::Paragraph(s) => format!("P {}", plain(s)),
                Block::Item(d, s) => format!("L{d} {}", plain(s)),
                Block::Rule => "---".into(),
                Block::Note(n) => format!("N {n}"),
            })
            .collect();
        assert_eq!(
            texts,
            [
                "P Clone Hero V1.1 fourth hotfix is here!",
                "L1 Fixed Stage Tour drums.",
                "L1 Added Santroller 2:",
                "L2 Linux",
                "H2 Downloads",
                "P Get it on TestFlight or the site.",
                "N Picture: Leaderboards logo",
                "---",
                "P OS · File",
                "P Windows · x64.zip",
                "N This post has a video: open it on clonehero.net to watch.",
            ]
        );
        let Block::Paragraph(s) = &b[0] else { panic!() };
        assert!(s.iter().any(|s| s.bold && s.text == "here"));
        let Block::Paragraph(s) = &b[5] else { panic!() };
        let links: Vec<_> = s.iter().filter_map(|s| s.link.clone()).collect();
        assert_eq!(links, ["https://testflight.apple.com/join/X", "https://clonehero.net/releases/"]);
        let Block::Paragraph(s) = &b[9] else { panic!() };
        assert!(s.iter().any(|s| s.code && s.text == "x64.zip"));
    }

    #[test]
    fn only_web_links() {
        assert_eq!(absolute("mailto:a@b.c"), None);
        assert_eq!(absolute("javascript:alert(1)"), None);
        assert_eq!(absolute("//cdn.x/y"), Some("https://cdn.x/y".into()));
    }

    /// TL_NEWS_FILE: a saved copy of the feed, to check every post parses.
    #[test]
    #[ignore]
    fn parses_a_saved_feed() {
        let Ok(p) = std::env::var("TL_NEWS_FILE") else { return };
        let feed: Feed = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
        for post in &feed.news {
            let b = blocks(&post.content);
            assert!(!b.is_empty(), "{} has nothing to show", post.name);
        }
        println!("{} posts, all parsed", feed.news.len());
    }
}
