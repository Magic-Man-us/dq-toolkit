//! HTML to markdown-ish text converter.
//!
//! Extracts readable content from HTML pages by stripping tags,
//! converting structural elements to markdown equivalents, and
//! removing scripts/styles/nav boilerplate.

use regex::Regex;
use std::sync::LazyLock;

// Boilerplate removal (each tag needs its own regex — no backreferences in rust regex)
static SCRIPT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<script[^>]*>.*?</script>").unwrap());
static STYLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<style[^>]*>.*?</style>").unwrap());
static NAV: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<nav[^>]*>.*?</nav>").unwrap());
static HEADER_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<header[^>]*>.*?</header>").unwrap());
static FOOTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<footer[^>]*>.*?</footer>").unwrap());
static NOSCRIPT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<noscript[^>]*>.*?</noscript>").unwrap());

// Headings — one regex per level
static H1: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<h1[^>]*>(.*?)</h1>").unwrap());
static H2: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<h2[^>]*>(.*?)</h2>").unwrap());
static H3: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<h3[^>]*>(.*?)</h3>").unwrap());
static H4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<h4[^>]*>(.*?)</h4>").unwrap());
static H5: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<h5[^>]*>(.*?)</h5>").unwrap());
static H6: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<h6[^>]*>(.*?)</h6>").unwrap());

// Structural
static PARAGRAPH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<p[^>]*>(.*?)</p>").unwrap());
static LIST_ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<li[^>]*>(.*?)</li>").unwrap());
static CODE_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<pre[^>]*><code[^>]*>(.*?)</code></pre>").unwrap());
static PRE_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<pre[^>]*>(.*?)</pre>").unwrap());
static INLINE_CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<code[^>]*>(.*?)</code>").unwrap());
static ANCHOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<a[^>]*>(.*?)</a>").unwrap());
static STRONG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?si)<strong[^>]*>(.*?)</strong>").unwrap());
static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<b[^>]*>(.*?)</b>").unwrap());
static EM_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<em[^>]*>(.*?)</em>").unwrap());
static I_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)<i[^>]*>(.*?)</i>").unwrap());
static BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?\s*>").unwrap());
static ALL_TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"&(amp|lt|gt|quot|apos|nbsp|mdash|ndash|#(\d+)|#x([0-9a-fA-F]+));").unwrap()
});
static MULTI_BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

pub fn html_to_text(html: &str) -> String {
    let mut text = html.to_string();

    // Remove boilerplate
    text = SCRIPT.replace_all(&text, "").into_owned();
    text = STYLE.replace_all(&text, "").into_owned();
    text = NAV.replace_all(&text, "").into_owned();
    text = HEADER_TAG.replace_all(&text, "").into_owned();
    text = FOOTER.replace_all(&text, "").into_owned();
    text = NOSCRIPT.replace_all(&text, "").into_owned();

    // Convert code blocks before headings (preserve code content)
    text = CODE_BLOCK
        .replace_all(&text, "\n```\n$1\n```\n")
        .into_owned();
    text = PRE_BLOCK
        .replace_all(&text, "\n```\n$1\n```\n")
        .into_owned();

    // Convert headings
    text = H1.replace_all(&text, "\n# $1\n").into_owned();
    text = H2.replace_all(&text, "\n## $1\n").into_owned();
    text = H3.replace_all(&text, "\n### $1\n").into_owned();
    text = H4.replace_all(&text, "\n#### $1\n").into_owned();
    text = H5.replace_all(&text, "\n##### $1\n").into_owned();
    text = H6.replace_all(&text, "\n###### $1\n").into_owned();

    // Structural
    text = PARAGRAPH.replace_all(&text, "\n$1\n").into_owned();
    text = LIST_ITEM.replace_all(&text, "\n- $1").into_owned();
    text = INLINE_CODE.replace_all(&text, "`$1`").into_owned();
    text = ANCHOR.replace_all(&text, "$1").into_owned();
    text = STRONG.replace_all(&text, "**$1**").into_owned();
    text = BOLD.replace_all(&text, "**$1**").into_owned();
    text = EM_TAG.replace_all(&text, "*$1*").into_owned();
    text = I_TAG.replace_all(&text, "*$1*").into_owned();
    text = BR.replace_all(&text, "\n").into_owned();

    // Strip remaining tags
    text = ALL_TAGS.replace_all(&text, "").into_owned();

    // Decode entities
    text = ENTITY
        .replace_all(&text, |caps: &regex::Captures| match &caps[1] {
            "amp" => "&".to_string(),
            "lt" => "<".to_string(),
            "gt" => ">".to_string(),
            "quot" => "\"".to_string(),
            "apos" => "'".to_string(),
            "nbsp" => " ".to_string(),
            "mdash" => "\u{2014}".to_string(),
            "ndash" => "\u{2013}".to_string(),
            _ if caps.get(3).is_some() => u32::from_str_radix(caps[3].as_ref(), 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_default(),
            _ if caps.get(2).is_some() => caps[2]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_default(),
            _ => String::new(),
        })
        .into_owned();

    text = MULTI_BLANK.replace_all(&text, "\n\n").into_owned();
    text.trim().to_string()
}
