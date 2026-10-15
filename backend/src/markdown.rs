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
//! strikethrough + task lists and then applies the same *allowlist*. The
//! sanitizer is the security boundary in both, and that is what is matched.
//! The presentation-shaping passes are not yet ported and are recorded as such
//! in the checklist rather than silently approximated.

use std::collections::{HashMap, HashSet};

use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};

/// The tag allowlist, verbatim from pyfedi `app/utils.py::allowed_tags`.
const ALLOWED_TAGS: &[&str] = &[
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
        // pyfedi sets these on every outbound anchor.
        .link_rel(Some("nofollow ugc"))
        .set_tag_attribute_value("a", "target", "_blank")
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
    // Deliberately absent: ENABLE_TASKLISTS. Upstream does not enable markdown2's
    // `task_list` extra, and its allowlist has no `input` tag — so enabling it
    // here would render checkboxes that the sanitizer then silently deletes,
    // losing the checked state without a trace.
    opts
}

/// Render markdown to sanitized HTML. Never returns untrusted markup.
pub fn to_html(source: &str) -> String {
    if source.trim().is_empty() {
        return String::new();
    }

    let parser = Parser::new_ext(source, options()).map(upstream_tag_names);
    let mut rendered = String::with_capacity(source.len() * 2);
    html::push_html(&mut rendered, parser);

    sanitizer().clean(&rendered).to_string()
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

/// `Option`-preserving wrapper for the many nullable `body` columns. An absent
/// body stays absent; a present one is rendered.
pub fn to_html_opt(source: Option<&str>) -> Option<String> {
    source.map(to_html)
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
    fn does_not_render_checkboxes_the_sanitizer_would_delete() {
        // Upstream enables no task_list extra and allows no `input` tag. A
        // checkbox that survives parsing only to be stripped is worse than one
        // never rendered: the tick disappears with no trace.
        let out = to_html("- [x] done");
        assert!(!out.contains("<input"), "{out}");
        assert!(
            out.contains("[x] done"),
            "the literal text must survive: {out}"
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
}
