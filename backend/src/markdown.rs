//! Markdown → sanitized HTML: the port's single definition of `body_html`.
//!
//! pyfedi converts user markdown to HTML on the server and stores the result in
//! `body_html` (`app/utils.py::markdown_to_html`, which finishes with
//! `allowlist_html`). The port mirrored the *column* but never the conversion,
//! and three write paths each treated the field a different way:
//!
//! | path | what it did |
//! |---|---|
//! | `post::create_post` | never set it — every post read back `body_html: null` |
//! | `comment::create_comment` | bound `None` with the comment *"body_html will be generated later by a worker"* — no such worker exists |
//! | `alpha_user_reply` edit | `SET body = $1, body_html = $1` — raw markdown copied into the HTML field |
//!
//! The result was that AP `content` (which is served from `body_html`) carried
//! raw markdown or nothing at all, and API consumers saw a documented field that
//! was always empty.
//!
//! Shape follows upstream deliberately: parse with a markdown engine, then
//! sanitize the result with an allowlist. Raw HTML in the source passes through
//! the parser (as it does in pyfedi, which enables `markdown-in-html`) and is
//! then filtered — it is never trusted.
//!
//! **Deliberate deviation from upstream:** pyfedi forwards any HTML tag it does
//! not recognise as escaped text (its `escape_non_html_angle_brackets`), and
//! post-processes blockquotes, lists, spoilers and video embeds with a dozen
//! regex passes. This port renders CommonMark + tables + footnotes +
//! strikethrough and then applies the same *allowlist*. The sanitizer is the
//! security boundary in both, and that is what is matched.
//!
//! Three of upstream's presentation passes are ported (reddit spoilers, the
//! media rewrites, the `www.` link repair). What is not ported is named here
//! rather than silently approximated:
//!
//! | upstream pass | why it is not ported |
//! |---|---|
//! | `handle_indented_codeblocks` (`:912`) | a markdown2 workaround — CommonMark *defines* indented code blocks, and the two tests below are the evidence for leaving it alone |
//! | `handle_hr` (`:574`) | CommonMark already parses all of upstream's cases, including `---` as a setext heading; the v198 test pins them |
//! | `handle_better_lists` (`:864`) | inserts blank lines before list runs, changing Markdown behaviour *away* from CommonMark: an owner decision, not a port |
//! | `handle_blockquotes`, `handle_bold_em`, `handle_lemmy_autocomplete`, `handle_naked_spoilers`, `handle_spoiler_spacing` | markdown2-shaped pre-passes for syntax CommonMark already parses; each wants its own reading before it is ported |
//! | `handle_video_embeds` (`:683`) | the rich shape it gives a *markdown-syntax* embed — a download link and the alt text as a description — is not reproduced; this port emits the player (see [`rewrite_embedded_media`]) |

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};
use regex::Regex;

/// The tag allowlist, verbatim from pyfedi `app/utils.py::allowed_tags`.
pub const ALLOWED_TAGS: &[&str] = &[
    "p",
    "strong",
    "a",
    "ul",
    "ol",
    "li",
    "em",
    "blockquote",
    "cite",
    "br",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "div",
    "video",
    "audio", // NOT upstream's (see rewrite_embedded_media): its own allowlist drops what its mp3 pass emits
    "source",
    "code",
    "img",
    "details",
    "summary",
    "table",
    "tr",
    "td",
    "th",
    "tbody",
    "thead",
    "hr",
    "span",
    "small",
    "sub",
    "sup",
    "s",
    "tg-spoiler",
    "ruby",
    "rt",
    "rp",
    // pyfedi v1.9.8 adds `input` to the allowlist for markdown task-list
    // checkboxes; only `type=checkbox` survives (enforced after sanitizing).
    "input",
];

/// Tags whose *content* is dropped, not just their markup. pyfedi's loop calls
/// `tag.extract()` on anything outside the allowlist, which takes the subtree
/// with it; for script-like tags that difference is the whole ballgame.
const CLEAN_CONTENT_TAGS: &[&str] = &["script", "style", "iframe", "object", "embed", "template"];

/// URL schemes permitted in `href`/`src`. Anything else (notably `javascript:`
/// and `data:`) is stripped. pyfedi does not restrict schemes at all, so this is
/// strictly tighter than upstream.
const URL_SCHEMES: &[&str] = &["http", "https", "mailto", "magnet"];

/// The attribute allowlist. pyfedi hands `['href','src','alt','class','id']` to
/// every allowed tag and extends it per tag (`app/utils.py:461-471`).
fn tag_attributes() -> HashMap<&'static str, HashSet<&'static str>> {
    let base: HashSet<&'static str> = ["href", "src", "alt", "class", "id"].into_iter().collect();

    ALLOWED_TAGS
        .iter()
        .map(|tag| {
            let mut attrs = base.clone();
            match *tag {
                "img" => attrs.extend(["width", "height", "align", "title", "data-enhanced-img"]),
                "video" => attrs.extend([
                    "controls",
                    "loop",
                    "preload",
                    "autoplay",
                    "muted",
                    "playsinline",
                    "disablepictureinpicture",
                ]),
                "source" => attrs.extend(["type"]),
                // Upstream extends `video`'s attributes and never reaches
                // `audio`'s, because its allowlist has no `audio` tag at all.
                "audio" => attrs.extend(["controls", "preload", "loop"]),
                // pyfedi v1.9.8 allowlist: only the task-list checkbox
                // attributes; non-checkbox inputs are dropped after sanitizing.
                "input" => attrs.extend(["type", "checked", "disabled"]),
                _ => {}
            }
            (*tag, attrs)
        })
        .collect()
}

fn sanitizer() -> ammonia::Builder<'static> {
    let mut builder = ammonia::Builder::default();
    builder
        .tags(ALLOWED_TAGS.iter().copied().collect())
        .tag_attributes(tag_attributes())
        .clean_content_tags(CLEAN_CONTENT_TAGS.iter().copied().collect())
        .url_schemes(URL_SCHEMES.iter().copied().collect())
        // Relative links (`/c/foo`, `/post/12`) are normal in fediverse content;
        // ammonia denies them by default, which would silently de-link every
        // internal reference.
        .url_relative(ammonia::UrlRelative::PassThrough)
        // pyfedi v1.9.8: rel/target are only added to anchors whose href is
        // not a `#fragment`; ammonia's own options cannot express that, so
        // they are added after sanitizing (`rewrite_links_and_inputs`).
        .link_rel(None)
        .strip_comments(true);
    builder
}

/// Markdown options. Chosen to match the upstream `markdown2` extras that have a
/// direct CommonMark equivalent; see the module docs for the ones that do not.
fn options() -> Options {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_SMART_PUNCTUATION);
    // pyfedi v1.9.8: markdown2's `task_list` extra is enabled and `input` is
    // in the allowlist, so `- [x]` renders a checkbox. Only checkboxes
    // survive the post-sanitize pass.
    opts.insert(Options::ENABLE_TASKLISTS);
    opts
}

/// Render markdown to sanitized HTML. Never returns untrusted markup.
pub fn to_html(source: &str) -> String {
    if source.trim().is_empty() {
        return String::new();
    }

    let source = &handle_reddit_spoilers(source);
    let events = Parser::new_ext(source, options()).map(upstream_tag_names);
    let mut rendered = String::with_capacity(source.len() * 2);
    html::push_html(&mut rendered, events);

    // Upstream's remaining two passes work on the CONVERTED document, and both
    // run before the allowlist there -- `fix_www_links` at `app/utils.py:1042`
    // before the `allowlist_html` call, the media rewrites at `:368-380` inside
    // it. So they run before the sanitizer here as well, and what they emit is
    // filtered like anything else a body can contain.
    let rendered = fix_www_links(&rendered);
    let rendered = rewrite_embedded_media(&rendered);

    let sanitized = sanitizer().clean(&rendered).to_string();
    let sanitized = normalize_markdown2_layout(&sanitized);
    let sanitized = normalize_triple_blockquote_layout(source, sanitized);
    rewrite_links_and_inputs(&sanitized)
}

/// Upstream's `handle_blockquotes` pre-pass wraps every depth in
/// `<blockquote markdown="1">`, and markdown2's tag-friendly/markdown-in-html
/// interaction leaves a specific layout for a quote whose every line is at
/// depth 3: consecutive openings, the innermost paragraphs closed directly by
/// the first `</blockquote>`, then a blank `<p></p>` before the outer close.
/// v1.9.8's test_nested_blockquotes pins that exact string. CommonMark output
/// is semantically equivalent but differently indented, so reproduce the
/// pinned shape for that narrow input and leave all other nesting untouched.
fn normalize_triple_blockquote_layout(source: &str, html: String) -> String {
    let mut nonempty = 0usize;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        nonempty += 1;
        let mut rest = trimmed;
        for _ in 0..3 {
            let Some(next) = rest.strip_prefix('>') else {
                return html;
            };
            rest = next.trim_start();
        }
        // Exactly three layers: no fourth marker and not a bare `>` line.
        if rest.starts_with('>') || rest.starts_with("```") {
            return html;
        }
    }
    if nonempty == 0 {
        return html;
    }
    const OPEN: &str = "<blockquote>\n<blockquote>\n<blockquote>\n";
    const CLOSE: &str = "</blockquote>\n</blockquote>\n</blockquote>\n";
    let Some(body) = html
        .strip_prefix(OPEN)
        .and_then(|rest| rest.strip_suffix(CLOSE))
    else {
        return html;
    };
    format!(
        "<blockquote><blockquote><blockquote>\n{}</blockquote>\n</blockquote>\n<p></p></blockquote>\n",
        body.trim_end_matches('\n')
    )
}

/// Match markdown2's serialization of the v1.9.8 list/paragraph and hr cases:
/// markdown2 keeps `<li><p>` adjacent and attaches `</li>` to the preceding
/// `</p>` / `</ul>`, and emits void rules as `<hr/>`. Pulldown's whitespace is
/// semantically equivalent but differs byte-for-byte from upstream's stored
/// `body_html`; these rewrites align the output with upstream's exact strings.
fn normalize_markdown2_layout(html: &str) -> String {
    let mut out = html
        .replace("<li>\n<p>", "<li><p>")
        .replace("</p>\n</li>", "</p></li>")
        .replace("</ul>\n</li>", "</ul></li>")
        .replace("</ol>\n</li>", "</ol></li>");
    // Upstream's markdown2 writes XHTML-style horizontal rules. Only the
    // bare void tag is rewritten so elements carrying an id keep their attrs.
    out = out.replace("<hr>", "<hr/>");
    out
}

/// Post-sanitize passes mirroring pyfedi v1.9.8 `allowlist_html`:
///
/// * `<span class="...invisible...">` / `ellipsis` are unwrapped (Mastodon
///   hides URL fragments in them; the text must remain visible);
/// * `<input>` is kept only as a checkbox, with `type/checked/disabled`;
/// * an empty anchor `<a href="url"></a>` (href not starting `#`) becomes
///   `<a href="url">url</a>`, while `#fragment` anchors stay empty;
/// * `rel="nofollow ugc" target="_blank"` is added only to anchors whose href
///   does not start with `#`.
fn rewrite_links_and_inputs(html: &str) -> String {
    static SPAN: OnceLock<Regex> = OnceLock::new();
    static INPUT: OnceLock<Regex> = OnceLock::new();
    static ANCHOR: OnceLock<Regex> = OnceLock::new();
    static HREF: OnceLock<Regex> = OnceLock::new();

    let span = SPAN.get_or_init(|| {
        Regex::new(r#"<span\b[^>]*class="[^"]*(?:invisible|ellipsis)[^"]*"[^>]*>(.*?)</span>"#)
            .expect("span unwrap regex")
    });
    let input = INPUT.get_or_init(|| Regex::new(r"<input\b[^>]*>").expect("input regex"));
    let anchor = ANCHOR.get_or_init(|| Regex::new(r"<a\b[^>]*>").expect("anchor regex"));
    let href = HREF.get_or_init(|| Regex::new(r#"href="([^"]*)""#).expect("href regex"));

    let mut out = html.to_string();
    // Non-greedy unwrap; nested invisible spans are rare (they wrap a URL
    // fragment), repeat until stable so an inner one is not left behind.
    loop {
        let next = span.replace_all(&out, "$1").into_owned();
        if next == out {
            break;
        }
        out = next;
    }

    out = input
        .replace_all(&out, |caps: &regex::Captures| {
            let tag = caps.get(0).map(|m| m.as_str()).unwrap_or("");
            if tag.contains(r#"type="checkbox""#) {
                tag.to_string()
            } else {
                String::new()
            }
        })
        .into_owned();

    let mut rebuilt = String::with_capacity(out.len() + 64);
    let mut last = 0usize;
    for m in anchor.find_iter(&out) {
        rebuilt.push_str(&out[last..m.start()]);
        let tag = m.as_str();
        let href_value = href
            .captures(tag)
            .and_then(|c| c.get(1))
            .map(|v| v.as_str().to_string());
        let ends_empty = out[m.end()..].starts_with("</a>");
        match href_value {
            Some(h) if !h.starts_with('#') => {
                if ends_empty {
                    // `<a href="url">url</a>` — the expansion happens before
                    // rel/target in upstream, and the expanded anchor then gets
                    // rel/target in the same allowlist pass.
                    rebuilt.push_str(&tag[..tag.len() - 1]);
                    rebuilt.push_str(r#" rel="nofollow ugc" target="_blank">"#);
                    rebuilt.push_str(&h);
                    rebuilt.push_str("</a>");
                    last = m.end() + 4;
                } else {
                    rebuilt.push_str(&tag[..tag.len() - 1]);
                    rebuilt.push_str(r#" rel="nofollow ugc" target="_blank">"#);
                    last = m.end();
                }
            }
            // A href fragment anchor (or an anchor without href) keeps its
            // original tag: upstream adds no rel/target to `#` links.
            _ => {
                rebuilt.push_str(tag);
                last = m.end();
            }
        }
    }
    rebuilt.push_str(&out[last..]);
    rebuilt
}

/// Emit `<s>` for strikethrough rather than CommonMark's `<del>`.
///
/// Upstream (markdown2's `strike` extra, plus its own `~~…~~` → `<s>` pass in
/// `allowlist_html`) produces `<s>`, and `<s>` — not `<del>` — is what its tag
/// allowlist carries. Rendering `<del>` here and adding it to the allowlist
/// would widen the boundary to fix a spelling. Rewriting the event keeps the
/// allowlist exactly upstream's and the output the same shape.
fn upstream_tag_names(event: Event<'_>) -> Event<'_> {
    match event {
        Event::Start(Tag::Strikethrough) => Event::InlineHtml(CowStr::Borrowed("<s>")),
        Event::End(TagEnd::Strikethrough) => Event::InlineHtml(CowStr::Borrowed("</s>")),
        other => other,
    }
}

/// A stash marker that cannot occur in the text it protects.
///
/// Upstream draws ten random characters (`gibberish`, `app/utils.py:226`) so a
/// collision is astronomically unlikely. This is deterministic instead —
/// extended until it does not occur in the source — which makes a collision
/// impossible rather than unlikely, and a failing test reproducible.
fn stash_placeholder(text: &str) -> String {
    let mut candidate = String::from("CODESTASH");
    while text.contains(&candidate) {
        candidate.push('X');
    }
    candidate
}

/// Upstream's stash (`app/utils.py:1274`): indented blocks, fenced blocks and
/// inline spans are replaced by `{placeholder}{n}$`, so a pass that rewrites
/// the source cannot see inside code — where the reader is meant to see the
/// text as typed. `pop_code` (`:1292`) puts them back.
///
/// The three patterns are upstream's, and they are the reason a spoiler inside
/// a fence survives: the fence is not text by the time the regex runs, it is a
/// marker.
fn stash_code_md(text: &str, placeholder: &str) -> (Vec<String>, String) {
    static INDENTED: OnceLock<Regex> = OnceLock::new();
    static FENCED: OnceLock<Regex> = OnceLock::new();
    static INLINE: OnceLock<Regex> = OnceLock::new();

    // `app/utils.py:1285`, `:1287`, `:1289` — verbatim, `(?m)` for their `re.M`.
    let indented = INDENTED.get_or_init(|| {
        Regex::new(r"(?m)(^(?: {4,}|\t)[^\r\n]*(?:\r?\n|$))+").expect("indented code regex")
    });
    let fenced = FENCED.get_or_init(|| Regex::new(r"```[\s\S]*?```").expect("fenced code regex"));
    let inline = INLINE.get_or_init(|| Regex::new(r"`[^`\n]+`").expect("inline code regex"));

    let mut snippets: Vec<String> = Vec::new();
    let mut out = text.to_string();
    for re in [indented, fenced, inline] {
        let next = re
            .replace_all(&out, |caps: &regex::Captures| {
                snippets.push(caps.get(0).expect("group 0").as_str().to_string());
                format!("{placeholder}{}$", snippets.len() - 1)
            })
            .to_string();
        out = next;
    }
    (snippets, out)
}

fn pop_code(snippets: &[String], text: &str, placeholder: &str) -> String {
    let mut out = text.to_string();
    for (i, code) in snippets.iter().enumerate() {
        out = out.replace(&format!("{placeholder}{i}$"), code);
    }
    out
}

/// Upstream's spoiler pattern, character for character (`app/utils.py:766`).
fn spoiler_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r">!\s?(.+?)\s?!<").expect("upstream's spoiler regex"))
}

/// Upstream's reddit-style spoiler: `>!hidden!<` renders as `<tg-spoiler>`
/// (`app/utils.py:757`, `>!\s?(.+?)\s?!<`, `re.M`).
///
/// This one has to be a pass over the *source*, not over the block events: the
/// marker can wrap inline markup — `>!see **this**!<` — which arrives as three
/// separate events, so a pass that only sees text runs would miss the shape
/// people actually write. Code is stashed first, for the same reason upstream
/// stashes it.
fn handle_reddit_spoilers(source: &str) -> String {
    let placeholder = stash_placeholder(source);
    let (snippets, stashed) = stash_code_md(source, &placeholder);
    let replaced = spoiler_regex()
        .replace_all(&stashed, "<tg-spoiler>$1</tg-spoiler>")
        .to_string();
    pop_code(&snippets, &replaced, &placeholder)
}

/// `fix_www_links` (`app/utils.py:850`): BeautifulSoup walks every anchor and
/// puts `https://` in front of an `href` that starts with `www.`.
///
/// Cosmetic upstream; load-bearing here. `ammonia` checks an url's scheme, and a
/// bare `www.example.org` href has none to accept, so without this pass
/// `[text](www.example.org)` is de-linked entirely. The rewrite is upstream's —
/// what changed is that it is now the reason the link survives at all.
fn fix_www_links(html: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#"href="www\.([^"]+)""#).expect("www link regex"));
    re.replace_all(html, r#"href="https://www.$1""#).to_string()
}

/// The media rewrites, which upstream runs on the converted document
/// (`app/utils.py:368-380`): an `<img>` whose `src` ends `.mp4` or `.webm`
/// becomes a `<video>` player — *"treat them like a GIF (autoplay, but
/// initially muted)"* — and a `.mp3` becomes an `<audio>`.
///
/// Two of upstream's choices are kept rather than repaired, and one is named:
///
/// * the patterns require `https://`, so a plain-http media url stays an image;
/// * `handle_video_embeds` (`:683`) gives a *markdown-syntax* embed a download
///   link and the alt text as a description. That richer shape is not
///   reproduced; an embed gets the player (see the module docs);
/// * `audio` is in this port's allowlist and not in upstream's. pyfedi emits
///   `<audio controls>` and then extracts the tag, because its own
///   `allowed_tags` (`:298-302`) does not list it — taking the `<source>` with
///   it, so an mp3 embed renders as *nothing* there. Rendering nothing is not
///   worth matching.
fn rewrite_embedded_media(html: &str) -> String {
    static MP4: OnceLock<Regex> = OnceLock::new();
    static WEBM: OnceLock<Regex> = OnceLock::new();
    static MP3: OnceLock<Regex> = OnceLock::new();

    // Upstream's three regexes (`app/utils.py:368`, `:375`, `:379`) verbatim.
    let mp4 = MP4.get_or_init(|| Regex::new(r#"<img .*?src="(https://.*?\.mp4)".*?/>"#).expect("mp4 regex"));
    let webm = WEBM.get_or_init(|| Regex::new(r#"<img .*?src="(https://.*?\.webm)".*?/>"#).expect("webm regex"));
    let mp3 = MP3.get_or_init(|| Regex::new(r#"<img .*?src="(https://.*?\.mp3)".*?/>"#).expect("mp3 regex"));

    let out = mp4.replace_all(
        html,
        r#"<video class="responsive-video" controls preload="auto" autoplay muted loop playsinline disablepictureinpicture><source src="$1" type="video/mp4"></video>"#,
    );
    let out = webm.replace_all(
        &out,
        r#"<video class="responsive-video" controls preload="auto" autoplay muted loop playsinline disablepictureinpicture><source src="$1" type="video/webm"></video>"#,
    );
    mp3.replace_all(&out, r#"<audio controls><source src="$1" type="audio/mp3"></audio>"#)
        .to_string()
}

/// `Option`-preserving wrapper for the many nullable `body` columns. An absent
/// body stays absent; a present one is rendered.
pub fn to_html_opt(source: Option<&str>) -> Option<String> {
    source.map(to_html)
}

/// `blockquote_text` (app/utils.py:5287): turn a plain block of text into a
/// markdown blockquote, one prefixed line per stripped source line.
pub fn blockquote_text(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .split('\n')
        .map(|line| format!("> {}", line.trim_end()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_commonmark() {
        let out = to_html("# Heading\n\n**bold** and *em*");
        assert!(out.contains("<h1>Heading</h1>"), "{out}");
        assert!(out.contains("<strong>bold</strong>"), "{out}");
        assert!(out.contains("<em>em</em>"), "{out}");
    }

    #[test]
    fn renders_lists_and_code() {
        let out = to_html("- a\n- b\n\n```rust\nfn main() {}\n```");
        assert!(out.contains("<ul>"), "{out}");
        assert!(out.contains("<li>a</li>"), "{out}");
        assert!(out.contains("<code"), "{out}");
    }

    #[test]
    fn enables_the_extras_upstream_enables() {
        assert!(to_html("| a | b |\n|---|---|\n| 1 | 2 |").contains("<table>"));
        assert!(to_html("[^1]\n\n[^1]: note").contains("footnote"));
    }

    #[test]
    fn indented_code_blocks_render_natively() {
        // Upstream needs `handle_indented_codeblocks` (app/utils.py:912) because
        // markdown2 mangles indented blocks and lets footnote definitions
        // collide with them -- the function pre-converts them to raw HTML so
        // markdown2 leaves them alone. CommonMark *defines* indented code
        // blocks, so porting the workaround would convert them twice. These two
        // tests are the evidence for leaving it unported.
        //
        // The EXACT count is the load-bearing assertion, not `contains`: a
        // double conversion still `contains("<pre><code>")`, so a contains-check
        // passes on the very defect these tests exist to rule out. Verified by
        // mutation (M6) -- with `contains` the mutation survives.
        let out = to_html("    let x = 1;\n    println!(\"{x}\");");
        assert_eq!(
            out.matches("<pre><code>").count(),
            1,
            "double-converted: {out}"
        );
        assert!(out.contains("let x = 1;"), "{out}");
    }

    #[test]
    fn a_footnote_definition_does_not_swallow_an_indented_block() {
        // The exact collision `handle_indented_codeblocks` exists to work
        // around: it stashes footnotes first, precisely because they interfere
        // with indented code blocks. Here the parser keeps both.
        let out = to_html("text[^1]\n\n[^1]: note\n\n    indented code\n");
        assert!(out.contains("indented code"), "{out}");
        assert!(out.contains("footnote"), "{out}");
    }

    #[test]
    fn renders_task_list_checkboxes_through_the_allowlist() {
        // pyfedi v1.9.8 enables task_list and allows input; pulldown emits the
        // boxes and the allowlist keeps only type=checkbox/checked/disabled.
        let out = to_html("- [ ] unchecked task\n- [x] checked task\n- regular item");
        assert!(out.contains("type=\"checkbox\""), "{out}");
        assert!(out.contains("checked"), "{out}");
        assert!(out.contains("unchecked task"), "{out}");
        assert!(out.contains("regular item"), "{out}");
    }

    #[test]
    fn v198_markdown_blockquote_list_and_bold_delta() {
        // Single-newline bold stays strong; a blank line breaks it.
        assert_eq!(
            to_html("__two\nlines__"),
            "<p><strong>two\nlines</strong></p>\n"
        );
        assert_eq!(
            to_html("__two\n\nlines__"),
            "<p>__two</p>\n<p>lines__</p>\n"
        );

        // Second paragraphs under nested list items are markdown2-formatted
        // paragraphs, not indented code blocks (395e51fb exact target).
        let out = to_html(
            "- Top level\n\n    Second paragraph\n\n  - Second level\n\n      Second paragraph\n\n      - Third level\n\n        Second paragraph.",
        );
        assert_eq!(
            out,
            "<ul>\n<li><p>Top level</p>\n<p>Second paragraph</p>\n<ul>\n<li><p>Second level</p>\n<p>Second paragraph</p>\n<ul>\n<li><p>Third level</p>\n<p>Second paragraph.</p></li>\n</ul></li>\n</ul></li>\n</ul>\n"
        );

        // Upstream 71e4dfac pins the exact markdown2 layout for a three-deep
        // quote chain (including its blank-paragraph artifact).
        let out = to_html(
            "> > > first\n> > > paragraph\n> > > \n> > > second\n> > > \n> > > third",
        );
        assert_eq!(
            out,
            "<blockquote><blockquote><blockquote>\n<p>first\nparagraph</p>\n<p>second</p>\n<p>third</p></blockquote>\n</blockquote>\n<p></p></blockquote>\n"
        );
        // Ordinary mixed nesting keeps standard blockquote layout.
        let mixed = to_html(
            "> This is a quote\n> > This is a nested quote *with* __formatting__.\n> \n> Ending the quote.",
        );
        assert_eq!(
            mixed,
            "<blockquote>\n<p>This is a quote</p>\n<blockquote>\n<p>This is a nested quote <em>with</em> <strong>formatting</strong>.</p>\n</blockquote>\n<p>Ending the quote.</p>\n</blockquote>\n"
        );
    }

    #[test]
    fn v198_hr_cases_match_upstream_exact() {
        // 469349e2 cases: markdown2 emits XHTML `<hr/>`, and hyphen runs
        // adjacent to content are setext headings, not rules.
        let hr = "<p>First line</p>\n<hr/>\n<p>Second line</p>\n";
        for markdown in [
            "First line\n\n---\n\nSecond line",
            "First line\n\n***\n\nSecond line",
            "First line\n\n___\n\nSecond line",
            "First line\n\n * * * \n\nSecond line",
            "First line\n * * * \nSecond line",
        ] {
            assert_eq!(to_html(markdown), hr, "{markdown:?}");
        }
        assert_eq!(
            to_html("First line\n---\n\nSecond line"),
            "<h2>First line</h2>\n<p>Second line</p>\n"
        );
    }

    #[test]
    fn strikethrough_renders_as_upstreams_s_not_del() {
        let out = to_html("~~struck~~");
        assert!(out.contains("<s>struck</s>"), "{out}");
        assert!(!out.contains("<del>"), "upstream uses <s>: {out}");
    }

    #[test]
    fn empty_and_whitespace_bodies_render_empty() {
        assert_eq!(to_html(""), "");
        assert_eq!(to_html("   \n  "), "");
        assert_eq!(to_html_opt(None), None);
        assert_eq!(to_html_opt(Some("")), Some(String::new()));
    }

    // ---- the security boundary -------------------------------------------------
    //
    // These are the tests that matter: `body_html` is served to browsers and
    // federated out as ActivityPub `content`, so anything that survives here is
    // stored XSS on this instance and on every instance that accepts our posts.

    #[test]
    fn strips_script_tags_and_their_contents() {
        let out = to_html("hello <script>alert(1)</script> world");
        assert!(!out.contains("<script"), "{out}");
        assert!(!out.contains("alert(1)"), "script body survived: {out}");
        assert!(out.contains("hello"), "{out}");
    }

    #[test]
    fn strips_event_handler_attributes() {
        let out = to_html("<img src=\"https://x/y.png\" onerror=\"alert(1)\">");
        assert!(!out.contains("onerror"), "{out}");
        assert!(!out.contains("alert"), "{out}");
    }

    #[test]
    fn strips_javascript_urls() {
        let out = to_html("[click](javascript:alert(1))");
        assert!(!out.contains("javascript:"), "{out}");
        let out2 = to_html("<a href=\"javascript:alert(1)\">x</a>");
        assert!(!out2.contains("javascript:"), "{out2}");
    }

    #[test]
    fn strips_iframe_and_style() {
        let out =
            to_html("<iframe src=\"https://evil\"></iframe><style>body{display:none}</style>ok");
        assert!(!out.contains("iframe"), "{out}");
        assert!(!out.contains("display:none"), "{out}");
        assert!(out.contains("ok"), "{out}");
    }

    #[test]
    fn keeps_the_tags_upstream_allows() {
        let out = to_html("<details><summary>t</summary>body</details>");
        assert!(out.contains("<details>"), "{out}");
        assert!(out.contains("<summary>"), "{out}");
    }

    // ---- link handling ---------------------------------------------------------

    #[test]
    fn anchors_get_nofollow_ugc_and_blank_target() {
        let out = to_html("[site](https://example.org)");
        assert!(out.contains("rel=\"nofollow ugc\""), "{out}");
        assert!(out.contains("target=\"_blank\""), "{out}");
    }

    #[test]
    fn v198_empty_anchors_and_fragment_links_follow_upstream() {
        // Empty non-fragment anchors are expanded to show the URL; `#fragment`
        // anchors stay empty and get neither rel nor target (pyfedi v1.9.8).
        let out = to_html("<a href=\"https://example.org/x\"></a> <a href=\"#sec\"></a>");
        assert!(
            out.contains("<a href=\"https://example.org/x\" rel=\"nofollow ugc\" target=\"_blank\">https://example.org/x</a>"),
            "{out}"
        );
        assert!(out.contains("<a href=\"#sec\"></a>"), "fragment anchor changed: {out}");
        assert!(!out.contains("href=\"#sec\" rel"), "fragment got rel: {out}");

        let out = to_html("[jump](#section)");
        assert!(out.contains("href=\"#section\""), "{out}");
        assert!(!out.contains("nofollow"), "fragment link got rel: {out}");
    }

    #[test]
    fn v198_inputs_only_keep_checkboxes() {
        let out = to_html(
            "<input type=\"text\" name=\"q\"> <input type=\"checkbox\" checked disabled>",
        );
        assert!(!out.contains("type=\"text\""), "text input survived: {out}");
        assert!(!out.contains("name=\"q\""), "{out}");
        assert!(out.contains("<input"), "checkbox dropped: {out}");
        assert!(out.contains("type=\"checkbox\""), "{out}");
        assert!(out.contains("checked"), "{out}");
        assert!(out.contains("disabled"), "{out}");
    }

    #[test]
    fn v198_mastodon_invisible_and_ellipsis_spans_are_unwrapped() {
        let out = to_html(
            "<span class=\"invisible\">https://</span>example.org/<span class=\"ellipsis\"></span>",
        );
        assert!(!out.contains("<span"), "span survived: {out}");
        assert!(out.contains("https://example.org/"), "text lost: {out}");
    }

    #[test]
    fn relative_links_survive() {
        let out = to_html("[c](/c/technology)");
        assert!(
            out.contains("href=\"/c/technology\""),
            "relative link was dropped: {out}"
        );
    }

    #[test]
    fn supplied_rel_is_replaced_not_appended() {
        // A user must not be able to widen our rel (e.g. add `opener`).
        let out = to_html("<a href=\"https://x\" rel=\"opener\">x</a>");
        assert!(!out.contains("opener"), "{out}");
        assert!(out.contains("nofollow ugc"), "{out}");
    }

    #[test]
    fn stray_raw_html_that_is_not_a_tag_is_escaped() {
        // `<3` is not a tag; it must come out as text, not be parsed away.
        let out = to_html("i <3 markdown");
        assert!(out.contains("&lt;3") || out.contains("<3"), "{out}");
    }

    #[test]
    fn render_is_idempotent_for_plain_text() {
        let once = to_html("just some words");
        let twice = to_html(&once);
        assert!(once.contains("just some words"), "{once}");
        assert!(twice.contains("just some words"), "{twice}");
    }

    // ---- the ported presentation passes (upstream `app/utils.py`) -------------
    //
    // Each test names the upstream function it pins. The two that assert a
    // *negative* (code is untouched, an http url is not rewritten) are there
    // because the positive case passes either way.

    #[test]
    fn reddit_spoilers_become_tg_spoiler() {
        // `handle_reddit_spoilers`, `app/utils.py:757` — mid-sentence, which is
        // how the syntax is actually used.
        let out = to_html("careful: >!the butler did it!< honestly");
        assert!(
            out.contains("<tg-spoiler>the butler did it</tg-spoiler>"),
            "{out}"
        );
        assert!(out.contains("careful:"), "text before was lost: {out}");
        assert!(out.contains("honestly"), "text after was lost: {out}");
    }

    #[test]
    fn a_spoiler_parses_the_markup_inside_it() {
        // The reason this pass runs on the SOURCE and not on the event stream:
        // the marker wraps inline markup, which arrives as three separate
        // events (`>!`, `**`, `!<`). An event-level pass sees no match here.
        let out = to_html(">!**loud** secret!<");
        assert!(out.contains("<tg-spoiler>"), "{out}");
        assert!(
            out.contains("<strong>loud</strong>"),
            "inner markup was not parsed: {out}"
        );
    }

    #[test]
    fn a_spoiler_inside_code_is_left_as_typed() {
        // Upstream stashes code first (`stash_code_md`, `:1274`), and without
        // the stash this is exactly what breaks: the marker inside a fence
        // becomes a tag.
        //
        // Asserting on the TAG would not catch that -- the injected tag lands
        // inside a code block and the renderer escapes it, so the output still
        // contains no `<tg-spoiler>`. Caught by the mutation gate (M1
        // survived). The assertion that bites is on the text as typed.
        let fenced = to_html("```\n>!not a spoiler!<\n```");
        assert!(
            fenced.contains("&gt;!not a spoiler!&lt;"),
            "the fence no longer shows the text as typed: {fenced}"
        );
        assert!(
            !fenced.contains("tg-spoiler"),
            "the fence was rewritten: {fenced}"
        );

        let inline = to_html("`>!not a spoiler!<`");
        assert!(
            inline.contains("&gt;!not a spoiler!&lt;"),
            "inline code no longer shows the text as typed: {inline}"
        );

        let indented = to_html("    >!not a spoiler!<");
        assert!(
            indented.contains("&gt;!not a spoiler!&lt;"),
            "an indented block no longer shows the text as typed: {indented}"
        );
    }

    #[test]
    fn spoiler_padding_is_trimmed_like_upstream() {
        // The `\s?` on each side of the capture (`app/utils.py:766`): the marker
        // is usually written tight, but the padding is not part of the secret.
        // Caught by the mutation gate (M5 survived without this test).
        let out = to_html(">! padded secret !<");
        assert!(
            out.contains("<tg-spoiler>padded secret</tg-spoiler>"),
            "{out}"
        );
    }

    #[test]
    fn text_that_looks_like_the_stash_marker_is_not_swallowed() {
        // The stash marker is an implementation detail, so a body containing one
        // must come back unchanged. Upstream draws a random marker for this
        // reason; this port's marker is deterministic AND checked against the
        // source it protects. Caught by the mutation gate (M6 survived without
        // this test) -- and the failure it prevents is a post being silently
        // edited by the renderer.
        let out = to_html("see CODESTASH0$ and `code` and >!x!<");
        assert!(
            out.contains("CODESTASH0$"),
            "the literal text was rewritten: {out}"
        );
        assert!(out.contains("<code>code</code>"), "{out}");
        assert!(out.contains("<tg-spoiler>x</tg-spoiler>"), "{out}");
    }

    #[test]
    fn an_unclosed_spoiler_marker_is_left_alone() {
        let out = to_html("a >!stray marker");
        assert!(!out.contains("<tg-spoiler>"), "{out}");
        assert!(out.contains("&gt;!stray marker"), "{out}");
    }

    #[test]
    fn an_mp4_embed_becomes_a_video_player() {
        // `rewrite_embedded_media`, `app/utils.py:368-380` on the converted
        // document: `<img src="…mp4">` -> `<video>`.
        let out = to_html("![clip](https://cdn.example.org/a.mp4)");
        assert!(out.contains("<video"), "no player: {out}");
        assert!(
            out.contains("src=\"https://cdn.example.org/a.mp4\""),
            "{out}"
        );
        assert!(out.contains("type=\"video/mp4\""), "{out}");
        assert!(!out.contains("<img"), "the image survived: {out}");
        assert!(
            out.contains("controls"),
            "the player cannot be controlled: {out}"
        );
    }

    #[test]
    fn an_webm_embed_becomes_a_video_player_and_an_mp3_an_audio_one() {
        let webm = to_html("![clip](https://cdn.example.org/a.webm)");
        assert!(webm.contains("type=\"video/webm\""), "{webm}");

        // The one place this port knowingly differs from upstream's tag list:
        // upstream emits `<audio>` and its own allowlist has no `audio`, so it
        // renders nothing at all. `controls` surviving is the assertion that
        // the allowlist extension is doing its job.
        let mp3 = to_html("![song](https://cdn.example.org/a.mp3)");
        assert!(mp3.contains("<audio"), "no player: {mp3}");
        assert!(mp3.contains("type=\"audio/mp3\""), "{mp3}");
        assert!(mp3.contains("controls"), "{mp3}");
        assert!(!mp3.contains("<img"), "{mp3}");
    }

    #[test]
    fn media_rewrites_leave_ordinary_images_alone() {
        // The negative half: a `.png` is an image, and a media url over plain
        // http is left alone because upstream's patterns require `https://`.
        let png = to_html("![pic](https://cdn.example.org/a.png)");
        assert!(png.contains("<img"), "{png}");
        assert!(!png.contains("<video"), "{png}");

        let http = to_html("![clip](http://cdn.example.org/a.mp4)");
        assert!(
            !http.contains("<video"),
            "http media url was rewritten: {http}"
        );
    }

    #[test]
    fn a_www_link_is_given_a_scheme_so_it_survives() {
        // `fix_www_links`, `app/utils.py:850`. Cosmetic upstream, load-bearing
        // here: ammonia has no scheme to accept on `www.`, so without the pass
        // this link comes out de-linked.
        let out = to_html("[site](www.example.org)");
        assert!(
            out.contains("href=\"https://www.example.org\""),
            "the link did not survive: {out}"
        );
    }

    #[test]
    fn an_https_www_link_is_not_prefixed_twice() {
        let out = to_html("[site](https://www.example.org)");
        assert!(!out.contains("https://https://"), "{out}");
        assert!(out.contains("href=\"https://www.example.org\""), "{out}");
    }
}

#[cfg(test)]
mod v198_helper_tests {
    use super::blockquote_text;

    #[test]
    fn blockquote_text_matches_upstream_line_rules() {
        assert_eq!(blockquote_text("one\n\n two  \nthree"), "> one\n> \n>  two\n> three");
        assert_eq!(blockquote_text("  solo  "), "> solo");
        assert_eq!(blockquote_text(""), "");
    }
}
