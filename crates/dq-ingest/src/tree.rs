//! Turn a markdown page into a progressive-disclosure filesystem tree.
//!
//! A page becomes a directory tree mirroring its heading hierarchy. Every emitted
//! file is at most [`MAX_LINES`] lines; a section longer than that is split at
//! semantic boundaries into ordered `part-NN.md` files, and any node with children
//! becomes a directory whose `index.md` carries the intro plus absolute-path links
//! to its children, its extracted artifacts, and its parent.
//!
//! Code blocks, scripts, templates, and assets are extracted out of the prose into
//! canonical typed directories (`examples/`, `scripts/`, `templates/`, `assets/`),
//! written as real files with the right extension, and replaced inline by an
//! absolute-path link — so the prose stays small and the artifacts stay runnable.

use crate::common::slugify;
use dq_engine::DocRecord;
use regex::Regex;
use std::path::PathBuf;
use std::sync::LazyLock;

/// Hard per-file line cap. Indivisible blocks (a whole code fence or table) are
/// kept intact even when they exceed this — a sliced code block is worse than a
/// slightly-long file — and such overflows are flagged via [`Emitted::overflow`].
pub const MAX_LINES: usize = 125;

/// Code blocks at or below this many lines, with no language, stay inline in the
/// prose rather than being extracted to a typed directory.
const INLINE_CODE_MAX_LINES: usize = 3;

/// Lines every emitted file adds around its body: the `# Title` heading and the
/// blank line under it. The body budget is [`MAX_LINES`] minus this, so the whole
/// file stays within the cap.
const HEADING_OVERHEAD: usize = 2;

static HEADING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(.+?)\s*#*$").expect("HEADING_RE"));
static FENCE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(```+|~~~+)\s*([A-Za-z0-9_+-]*)").expect("FENCE_RE"));
static IMAGE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"!\[[^\]]*\]\(([^)]+)\)").expect("IMAGE_RE"));

// ── heading tree ─────────────────────────────────────────────────────────────

/// One heading and the prose directly under it (before any child heading).
#[derive(Debug)]
pub struct Node {
    pub title: String,
    pub level: usize,
    pub body: Vec<String>,
    pub children: Vec<Node>,
}

impl Node {
    fn new(title: &str, level: usize) -> Self {
        Node {
            title: title.to_string(),
            level,
            body: Vec::new(),
            children: Vec::new(),
        }
    }

    fn push_descendant(&mut self, node: Node) {
        // Walk the rightmost spine to the deepest open ancestor whose level is
        // shallower than the incoming node, and attach there.
        match self.children.last_mut() {
            Some(last) if last.level < node.level => last.push_descendant(node),
            _ => self.children.push(node),
        }
    }
}

/// Parse `content` into a tree rooted at `root_title`. Headings deeper than
/// `max_level` are left in their parent's body (not split into their own node),
/// so `max_level = 2` keeps `###`+ content folded into the enclosing `##` section.
pub fn parse_tree(content: &str, root_title: &str, max_level: usize) -> Node {
    let mut root = Node::new(root_title, 0);
    let mut in_fence = false;

    for line in content.lines() {
        if FENCE_RE.is_match(line) {
            in_fence = !in_fence;
        }
        let heading = (!in_fence)
            .then(|| HEADING_RE.captures(line))
            .flatten()
            .map(|c| (c[1].len(), c[2].trim().to_string()))
            .filter(|(level, _)| *level <= max_level);

        match heading {
            Some((level, title)) => root.push_descendant(Node::new(&title, level)),
            None => deepest_open(&mut root).body.push(line.to_string()),
        }
    }
    root
}

/// The node currently accepting body lines: the deepest node on the rightmost spine.
fn deepest_open(node: &mut Node) -> &mut Node {
    if node.children.last().is_some() {
        deepest_open(node.children.last_mut().expect("checked is_some"))
    } else {
        node
    }
}

// ── artifact extraction + classification ─────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Example,
    Script,
    Template,
    Asset,
}

impl ArtifactKind {
    /// The canonical typed directory this artifact is written under.
    pub fn dir(self) -> &'static str {
        match self {
            ArtifactKind::Example => "examples",
            ArtifactKind::Script => "scripts",
            ArtifactKind::Template => "templates",
            ArtifactKind::Asset => "assets",
        }
    }
}

/// A fenced block lifted out of the prose, to be written as a real file.
#[derive(Debug)]
pub struct Artifact {
    pub kind: ArtifactKind,
    pub filename: String,
    pub content: String,
}

/// Classify a fenced code block. Bias is toward `Example` — only a strong signal
/// promotes a block to script (shebang or a multi-line shell program) or template
/// (placeholder markers in a config-shaped language).
fn classify(lang: &str, code: &str) -> ArtifactKind {
    let lang = lang.trim().to_lowercase();
    let first = code.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    if first.trim_start().starts_with("#!") {
        return ArtifactKind::Script;
    }
    let shellish = matches!(lang.as_str(), "bash" | "sh" | "shell" | "zsh" | "console");
    if shellish && code.lines().filter(|l| !l.trim().is_empty()).count() > 1 {
        return ArtifactKind::Script;
    }
    let configish = matches!(
        lang.as_str(),
        "yaml" | "yml" | "toml" | "json" | "ini" | "env" | "dockerfile" | "hcl" | "tf" | ""
    );
    let has_placeholder =
        code.contains("{{") || code.contains("${") || code.to_lowercase().contains("<your");
    if configish && has_placeholder {
        return ArtifactKind::Template;
    }
    ArtifactKind::Example
}

/// File extension for a fence language; unknown languages fall back to `txt`.
fn ext_for_lang(lang: &str) -> &'static str {
    match lang.trim().to_lowercase().as_str() {
        "python" | "py" => "py",
        "rust" | "rs" => "rs",
        "typescript" | "ts" => "ts",
        "tsx" => "tsx",
        "javascript" | "js" => "js",
        "jsx" => "jsx",
        "go" | "golang" => "go",
        "bash" | "sh" | "shell" | "zsh" | "console" => "sh",
        "yaml" | "yml" => "yaml",
        "json" => "json",
        "toml" => "toml",
        "sql" => "sql",
        "html" => "html",
        "css" => "css",
        "java" => "java",
        "c" => "c",
        "cpp" | "c++" => "cpp",
        "ruby" | "rb" => "rb",
        "dockerfile" => "dockerfile",
        _ => "txt",
    }
}

/// Pull fenced code blocks out of `body`, returning the prose (with each extracted
/// block replaced by an absolute-path link) and the artifacts. Short, unlabelled
/// snippets stay inline. `link_base` is the absolute link prefix for this node;
/// `slug` seeds artifact filenames.
fn extract_artifacts(body: &[String], link_base: &str, slug: &str) -> (Vec<String>, Vec<Artifact>) {
    let mut prose: Vec<String> = Vec::new();
    let mut artifacts: Vec<Artifact> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let Some(caps) = FENCE_RE.captures(&body[i]) else {
            // Relative image -> asset link; remote images are left as-is.
            prose.push(rewrite_images(&body[i], link_base, slug, &mut artifacts));
            i += 1;
            continue;
        };
        let fence = caps[1].to_string();
        let lang = caps[2].to_string();
        let mut code: Vec<String> = Vec::new();
        let mut j = i + 1;
        while j < body.len() && !body[j].trim_start().starts_with(&fence) {
            code.push(body[j].clone());
            j += 1;
        }
        let block = code.join("\n");
        let body_lines = code.iter().filter(|l| !l.trim().is_empty()).count();
        if lang.is_empty() && body_lines <= INLINE_CODE_MAX_LINES {
            // Keep the whole fenced block inline.
            let end = j.min(body.len() - 1);
            prose.extend(body[i..=end].iter().cloned());
        } else {
            let kind = classify(&lang, &block);
            let n = artifacts.len() + 1;
            let filename = format!("{slug}-{n:02}.{}", ext_for_lang(&lang));
            let link = format!("{}/{}/{}", link_base, kind.dir(), filename);
            prose.push(format!("[`{filename}`]({link})"));
            artifacts.push(Artifact {
                kind,
                filename,
                content: block,
            });
        }
        i = j + 1;
    }
    (prose, artifacts)
}

/// Rewrite a relative markdown image into an `assets/` link; collect it as an
/// asset artifact (its content is the original ref, resolved later by the fetcher).
fn rewrite_images(
    line: &str,
    link_base: &str,
    slug: &str,
    artifacts: &mut Vec<Artifact>,
) -> String {
    let mut out = line.to_string();
    for caps in IMAGE_RE.captures_iter(line) {
        let src = caps[1].trim();
        if src.starts_with("http://") || src.starts_with("https://") || src.starts_with('/') {
            continue;
        }
        let name = src.rsplit('/').next().unwrap_or(src);
        let filename = format!("{slug}-{name}");
        let link = format!("{}/{}/{}", link_base, ArtifactKind::Asset.dir(), filename);
        out = out.replace(&caps[1], &link);
        artifacts.push(Artifact {
            kind: ArtifactKind::Asset,
            filename,
            content: src.to_string(),
        });
    }
    out
}

// ── segmentation ─────────────────────────────────────────────────────────────

/// A run of lines treated as a unit. `atomic` blocks (a whole code fence or table)
/// are never split — they overflow `max_lines` intact; prose blocks may be
/// line-split as a last resort.
struct Block {
    lines: Vec<String>,
    atomic: bool,
}

/// Split prose into ≤`max_lines` segments at block boundaries. A code fence or
/// table is kept whole even when it exceeds `max_lines` (a sliced code block is
/// worse than a long file); an oversize prose block is line-split as a last resort.
pub fn segment(lines: &[String], max_lines: usize) -> Vec<Vec<String>> {
    let mut segments: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let flush = |cur: &mut Vec<String>, segs: &mut Vec<Vec<String>>| {
        if !cur.is_empty() {
            segs.push(std::mem::take(cur));
        }
    };

    for block in into_blocks(lines) {
        if block.lines.len() > max_lines {
            flush(&mut current, &mut segments);
            if block.atomic {
                segments.push(block.lines); // kept whole, overflow flagged by caller
            } else {
                for chunk in block.lines.chunks(max_lines) {
                    segments.push(chunk.to_vec());
                }
            }
            continue;
        }
        if !current.is_empty() && current.len() + 1 + block.lines.len() > max_lines {
            flush(&mut current, &mut segments);
        }
        if !current.is_empty() {
            current.push(String::new());
        }
        current.extend(block.lines);
    }
    flush(&mut current, &mut segments);
    segments
}

/// Group lines into blocks: a fenced code block and a pipe table are atomic;
/// blank-line-delimited paragraphs are non-atomic prose.
fn into_blocks(lines: &[String]) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let flush_para = |para: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block {
                lines: std::mem::take(para),
                atomic: false,
            });
        }
    };
    let mut i = 0;
    while i < lines.len() {
        if let Some(caps) = FENCE_RE.captures(&lines[i]) {
            flush_para(&mut para, &mut blocks);
            let fence = caps[1].to_string();
            let mut block = vec![lines[i].clone()];
            let mut j = i + 1;
            while j < lines.len() {
                block.push(lines[j].clone());
                if lines[j].trim_start().starts_with(&fence) {
                    break;
                }
                j += 1;
            }
            blocks.push(Block {
                lines: block,
                atomic: true,
            });
            i = j + 1;
            continue;
        }
        if lines[i].trim_start().starts_with('|') {
            flush_para(&mut para, &mut blocks);
            let mut table = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                table.push(lines[i].clone());
                i += 1;
            }
            blocks.push(Block {
                lines: table,
                atomic: true,
            });
            continue;
        }
        if lines[i].trim().is_empty() {
            flush_para(&mut para, &mut blocks);
        } else {
            para.push(lines[i].clone());
        }
        i += 1;
    }
    flush_para(&mut para, &mut blocks);
    blocks
}

// ── emitter ──────────────────────────────────────────────────────────────────

/// Where the tree is written and how its links are rooted.
pub struct TreeConfig {
    /// Filesystem directory the doc-set tree is written under.
    pub out_root: PathBuf,
    /// Absolute link prefix for cross-references (e.g. `/strands`).
    pub link_root: String,
    /// Doc-set id stamped onto every record.
    pub site: String,
    /// Per-file line cap.
    pub max_lines: usize,
    /// The current page's llms.txt `## Section` grouping, stamped onto its records.
    pub category: Option<String>,
}

impl TreeConfig {
    /// Lines available for body content, after reserving the heading overhead.
    fn body_budget(&self) -> usize {
        self.max_lines.saturating_sub(HEADING_OVERHEAD)
    }
}

/// One file written to the tree, plus the record that indexes it.
pub struct Emitted {
    pub record: DocRecord,
    pub overflow: bool,
}

/// Emit a parsed page tree to disk under `cfg.out_root`, returning the doc records
/// for the index. `page_path` is the page's slash path under the doc set (it seeds
/// both the on-disk location and the absolute links).
pub fn emit_tree(root: &Node, page_path: &str, cfg: &TreeConfig) -> std::io::Result<Vec<Emitted>> {
    let mut out: Vec<Emitted> = Vec::new();
    // The page root's own body plus its section children are emitted as a directory.
    emit_node(root, page_path, None, cfg, &mut out)?;
    Ok(out)
}

/// Emit one node. `rel` is its slash path under the doc set; `parent_link` is the
/// absolute link to the parent's index (for the `↑` up-link), or `None` at the root.
fn emit_node(
    node: &Node,
    rel: &str,
    parent_link: Option<&str>,
    cfg: &TreeConfig,
    out: &mut Vec<Emitted>,
) -> std::io::Result<()> {
    let slug = last_segment(rel);
    let link_base = format!("{}/{}", cfg.link_root.trim_end_matches('/'), rel);
    let (prose, artifacts) = extract_artifacts(&node.body, &link_base, &slug);
    write_artifacts(&artifacts, rel, cfg, out)?;
    let artifact_links = artifact_link_lines(&artifacts, &link_base);
    let segments = segment(&prose, cfg.body_budget());

    // A leaf whose intro + nav fits one file stays a single file; everything else
    // becomes a directory with an index and ordered part-NN files.
    if emits_as_file(node, cfg) {
        let mut lines = segments.into_iter().next().unwrap_or_default();
        let nav = build_nav(parent_link, &[], &artifact_links, &[]);
        lines.extend(nav);
        write_record(rel, &node.title, node.level, lines, cfg, out)?;
        return Ok(());
    }

    std::fs::create_dir_all(cfg.out_root.join(rel))?;
    let child_links: Vec<(String, String)> = node
        .children
        .iter()
        .map(|c| {
            let cslug = node_slug(&c.title);
            let target = if emits_as_file(c, cfg) {
                format!("{link_base}/{cslug}.md")
            } else {
                format!("{link_base}/{cslug}/index.md")
            };
            (c.title.clone(), target)
        })
        .collect();

    // Decide whether the intro fits in index.md alongside the nav (sized for the
    // worst case where every segment is a separate part). If not, index.md is
    // nav-only and all segments become parts.
    let part_links_all = part_links(&link_base, segments.len());
    let nav_worst = build_nav(parent_link, &child_links, &artifact_links, &part_links_all);
    let intro_len = segments.first().map_or(0, |s| s.len());
    let inline_intro = intro_len + nav_worst.len() <= cfg.body_budget();

    let (intro, parts): (Vec<String>, Vec<Vec<String>>) = if inline_intro {
        let mut it = segments.into_iter();
        (it.next().unwrap_or_default(), it.collect())
    } else {
        (Vec::new(), segments)
    };

    let parts_links = part_links(&link_base, parts.len());
    let mut index_lines = intro;
    index_lines.extend(build_nav(
        parent_link,
        &child_links,
        &artifact_links,
        &parts_links,
    ));
    write_record(
        &format!("{rel}/index"),
        &node.title,
        node.level,
        index_lines,
        cfg,
        out,
    )?;

    for (i, seg) in parts.into_iter().enumerate() {
        let n = i + 1;
        let title = format!("{} (part {n})", node.title);
        write_record(
            &format!("{rel}/part-{n:02}"),
            &title,
            node.level,
            seg,
            cfg,
            out,
        )?;
    }

    let this_index = format!("{link_base}/index");
    for child in &node.children {
        let cslug = node_slug(&child.title);
        emit_node(
            child,
            &format!("{rel}/{cslug}"),
            Some(&this_index),
            cfg,
            out,
        )?;
    }
    Ok(())
}

/// Whether `node` emits as a single file: no children, and its one intro segment
/// plus its nav block fits the line cap. Deterministic so a parent and the child's
/// own emission agree on the link target.
fn emits_as_file(node: &Node, cfg: &TreeConfig) -> bool {
    if !node.children.is_empty() {
        return false;
    }
    let (prose, artifacts) = extract_artifacts(&node.body, "", "x");
    let segments = segment(&prose, cfg.body_budget());
    if segments.len() > 1 {
        return false;
    }
    let artifact_links = artifact_link_lines(&artifacts, "");
    let nav = build_nav(Some(""), &[], &artifact_links, &[]);
    segments.first().map_or(0, |s| s.len()) + nav.len() <= cfg.body_budget()
}

fn part_links(link_base: &str, count: usize) -> Vec<(String, String)> {
    (1..=count)
        .map(|n| (format!("part {n}"), format!("{link_base}/part-{n:02}.md")))
        .collect()
}

fn write_artifacts(
    artifacts: &[Artifact],
    rel: &str,
    cfg: &TreeConfig,
    out: &mut Vec<Emitted>,
) -> std::io::Result<()> {
    for a in artifacts {
        if a.kind == ArtifactKind::Asset {
            continue; // asset bytes are resolved by the fetcher, not written here
        }
        let path = cfg.out_root.join(a.kind.dir()).join(rel).join(&a.filename);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, format!("{}\n", a.content.trim_end()))?;
        let overflow = a.content.lines().count() > cfg.max_lines;
        out.push(Emitted {
            record: DocRecord {
                title: a.filename.clone(),
                anchor: None,
                heading_level: 0,
                md_text: a.content.clone(),
                url: format!(
                    "{}/{}/{}/{}",
                    cfg.link_root.trim_end_matches('/'),
                    a.kind.dir(),
                    rel,
                    a.filename
                ),
                page: format!("{}/{}/{}", a.kind.dir(), rel, a.filename),
                source_site: cfg.site.clone(),
                category: cfg.category.clone(),
            },
            overflow,
        });
    }
    Ok(())
}

fn write_record(
    file_rel: &str,
    title: &str,
    level: usize,
    lines: Vec<String>,
    cfg: &TreeConfig,
    out: &mut Vec<Emitted>,
) -> std::io::Result<()> {
    let body = lines.join("\n");
    let path = cfg.out_root.join(format!("{file_rel}.md"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let heading = "#".repeat(level.clamp(1, 6));
    std::fs::write(&path, format!("{heading} {title}\n\n{}\n", body.trim_end()))?;
    let overflow = lines.len() + HEADING_OVERHEAD > cfg.max_lines;
    out.push(Emitted {
        record: DocRecord {
            title: title.to_string(),
            anchor: None,
            heading_level: level as i32,
            md_text: body,
            url: format!("{}/{}.md", cfg.link_root.trim_end_matches('/'), file_rel),
            page: file_rel.to_string(),
            source_site: cfg.site.clone(),
            category: cfg.category.clone(),
        },
        overflow,
    });
    Ok(())
}

fn artifact_link_lines(artifacts: &[Artifact], link_base: &str) -> Vec<(String, String)> {
    artifacts
        .iter()
        .filter(|a| a.kind != ArtifactKind::Asset)
        .map(|a| {
            (
                a.filename.clone(),
                format!("{}/{}/{}", link_base, a.kind.dir(), a.filename),
            )
        })
        .collect()
}

/// The navigation block: parent up-link, child sections, artifacts, and overflow
/// parts. Empty when there is nothing to link.
fn build_nav(
    parent_link: Option<&str>,
    children: &[(String, String)],
    artifacts: &[(String, String)],
    parts: &[(String, String)],
) -> Vec<String> {
    if parent_link.is_none() && children.is_empty() && artifacts.is_empty() && parts.is_empty() {
        return Vec::new();
    }
    let mut nav = vec![String::new(), "---".to_string()];
    if let Some(p) = parent_link {
        nav.push(format!("↑ [up]({p}.md)"));
    }
    push_links(&mut nav, "Sections", children);
    push_links(&mut nav, "Artifacts", artifacts);
    push_links(&mut nav, "More", parts);
    nav
}

fn push_links(nav: &mut Vec<String>, header: &str, items: &[(String, String)]) {
    if items.is_empty() {
        return;
    }
    nav.push(format!("## {header}"));
    for (label, link) in items {
        nav.push(format!("- [{label}]({link})"));
    }
}

fn last_segment(rel: &str) -> String {
    rel.rsplit('/').next().unwrap_or(rel).to_string()
}

/// Filesystem slug for a heading: slugified, with any trailing doc extension
/// removed so a section literally titled `foo.md` doesn't yield `foo.md.md`.
fn node_slug(title: &str) -> String {
    crate::common::strip_extension(&slugify(title))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    #[test]
    fn parse_nests_by_heading_level_and_respects_max() {
        let md = "# Top\nintro\n## A\na body\n### A1\ndeep\n## B\nb body";
        let root = parse_tree(md, "Page", 2);
        // Top is a level-1 child; A and B are its level-2 children; A1 (level 3 >
        // max 2) stays in A's body rather than becoming its own node.
        assert_eq!(root.children.len(), 1);
        let top = &root.children[0];
        assert_eq!(top.title, "Top");
        assert_eq!(top.children.len(), 2);
        assert_eq!(top.children[0].title, "A");
        assert!(top.children[0].body.iter().any(|l| l.contains("A1")));
        assert_eq!(top.children[1].title, "B");
    }

    #[test]
    fn headings_inside_fences_are_not_split() {
        let md = "# T\n```\n# not a heading\ncode\n```\ntail";
        let root = parse_tree(md, "Page", 3);
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].title, "T");
    }

    #[test]
    fn classify_biases_to_example_promotes_on_signal() {
        assert_eq!(classify("python", "print(1)"), ArtifactKind::Example);
        assert_eq!(classify("bash", "set -e\nmake build"), ArtifactKind::Script);
        assert_eq!(
            classify("", "#!/usr/bin/env bash\necho hi"),
            ArtifactKind::Script
        );
        assert_eq!(classify("yaml", "key: {{ value }}"), ArtifactKind::Template);
        assert_eq!(classify("yaml", "key: literal"), ArtifactKind::Example);
    }

    #[test]
    fn ext_maps_known_languages() {
        assert_eq!(ext_for_lang("Python"), "py");
        assert_eq!(ext_for_lang("rust"), "rs");
        assert_eq!(ext_for_lang("whatever"), "txt");
    }

    #[test]
    fn extract_pulls_code_keeps_short_inline() {
        let body = lines("prose\n```python\nimport os\nos.getcwd()\nprint('x')\nprint('y')\n```\nmore\n```\nx=1\n```");
        let (prose, arts) = extract_artifacts(&body, "/strands/page", "page");
        assert_eq!(arts.len(), 1, "only the python block extracts");
        assert_eq!(arts[0].kind, ArtifactKind::Example);
        assert!(prose
            .iter()
            .any(|l| l.contains("[`page-01.py`](/strands/page/examples/page-01.py)")));
        assert!(
            prose.iter().any(|l| l.contains("x=1")),
            "short unlabelled fence stays inline"
        );
    }

    #[test]
    fn segment_packs_and_keeps_atomic_blocks_whole() {
        let big_code: String = std::iter::once("```".to_string())
            .chain((0..200).map(|i| format!("line {i}")))
            .chain(std::iter::once("```".to_string()))
            .collect::<Vec<_>>()
            .join("\n");
        let segs = segment(&lines(&big_code), 125);
        assert_eq!(segs.len(), 1, "an oversize code block is one whole segment");
        assert!(segs[0].len() > 125);

        let prose = lines(&(0..400).map(|i| format!("p{i}\n")).collect::<String>());
        let segs = segment(&prose, 125);
        assert!(segs.len() >= 2);
        assert!(segs.iter().all(|s| s.len() <= 125));
    }

    #[test]
    fn emit_writes_tree_files_and_records() {
        let dir = std::env::temp_dir().join(format!("dq_tree_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let md = "# Hooks\nHooks extend the agent.\n## Lifecycle\nThe lifecycle phases.\n## Events\nEvents fire.";
        let root = parse_tree(md, "hooks", 3);
        let cfg = TreeConfig {
            out_root: dir.clone(),
            link_root: "/strands".to_string(),
            site: "strands".to_string(),
            max_lines: 125,
            category: Some("Docs".to_string()),
        };
        let emitted = emit_tree(&root, "hooks", &cfg).unwrap();
        // Top-level index, the nested section index, and the two leaf sections.
        assert!(dir.join("hooks/index.md").exists());
        assert!(dir.join("hooks/hooks/index.md").exists());
        assert!(dir.join("hooks/hooks/lifecycle.md").exists());
        assert!(dir.join("hooks/hooks/events.md").exists());
        let index = std::fs::read_to_string(dir.join("hooks/index.md")).unwrap();
        assert!(index.contains("## Sections"));
        assert!(index.contains("/strands/hooks/"));
        assert!(emitted.iter().all(|e| !e.overflow));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
