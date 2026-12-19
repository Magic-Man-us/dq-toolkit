//! Experimental local ranking over a single search window. No additional retrieval.
use crate::query::SearchHit;
use percent_encoding::percent_decode_str;
use std::collections::HashSet;
use url::Url;

pub(crate) const DEPTH: usize = 20;

fn compact(text: &str) -> String {
    percent_decode_str(text)
        .decode_utf8_lossy()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(crate) fn terms(text: &str) -> HashSet<String> {
    let mut separated = String::new();
    let mut lower = false;
    for c in percent_decode_str(text).decode_utf8_lossy().chars() {
        if lower && c.is_ascii_uppercase() {
            separated.push(' ');
        }
        lower = c.is_ascii_lowercase();
        separated.push(c);
    }
    separated
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() > 2)
        .map(|s| {
            if s.chars().count() > 4 {
                s.strip_suffix('s').unwrap_or(s)
            } else {
                s
            }
        })
        .map(str::to_owned)
        .collect()
}

/// Resolve ordinary Markdown links. Some sites mirror docs under a path
/// prefix, so accept a unique same-origin suffix for root-relative links.
fn destination(source: &Url, link: &str, pages: &[Url]) -> Option<usize> {
    let mut target = source.join(link).ok()?;
    target.set_fragment(None);
    if let Some(i) = pages.iter().position(|p| *p == target) {
        return Some(i);
    }
    if !link.starts_with('/') || link.starts_with("//") || target.origin() != source.origin() {
        return None;
    }
    let mut matches = pages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.origin() == source.origin() && p.path().ends_with(target.path()));
    let (i, _) = matches.next()?;
    matches.next().is_none().then_some(i)
}

fn votes(hits: &[SearchHit], docs: &[(usize, usize)], pages: &[Url]) -> Vec<u32> {
    // At most 20 distinct pages. Each source can vote once per target page.
    let mut voters = vec![0u32; pages.len()];
    for &(slot, source) in docs {
        for part in hits[slot].snippet.split("](").skip(1) {
            let link = part
                .split([')', ' ', '\n', '\t', '\r'])
                .next()
                .unwrap_or("");
            if link.is_empty() || link.starts_with('#') {
                continue;
            }
            if let Some(i) = destination(&pages[source], link, pages) {
                if i != source {
                    voters[i] |= 1 << source;
                }
            }
        }
    }
    voters
}

pub(crate) fn rerank(query: &str, hits: &mut [SearchHit]) {
    let symbol = compact(query);
    if symbol.is_empty() {
        return;
    }
    let mut pages = Vec::new();
    let mut docs = Vec::new();
    for (slot, hit) in hits.iter().take(DEPTH).enumerate() {
        if hit.handle.kind != "doc" {
            continue;
        }
        let Ok(mut page) = Url::parse(&hit.url) else {
            continue;
        };
        if !matches!(page.scheme(), "http" | "https") {
            continue;
        }
        page.set_fragment(None);
        let id = pages.iter().position(|p| *p == page).unwrap_or_else(|| {
            pages.push(page);
            pages.len() - 1
        });
        docs.push((slot, id));
    }
    if docs.len() < 2 {
        return;
    }
    let words = terms(query);
    let multi = query.split_whitespace().nth(1).is_some();
    let voters = votes(hits, &docs, &pages);
    let mut scores = Vec::new();
    for &(i, page) in &docs {
        let hit = &hits[i];
        let anchor = hit.url.split_once('#').map_or("", |(_, fragment)| fragment);
        let path = pages[page].path().trim_end_matches('/');
        let exact = symbol == compact(&hit.signature) || symbol == compact(anchor);
        let qualified = !multi
            && query.contains('.')
            && symbol == compact(path.rsplit('/').next().unwrap_or(""));
        let mut heading = terms(&hit.signature);
        heading.extend(terms(anchor));
        let parent = terms(&path.rsplit('/').take(2).collect::<Vec<_>>().join("/"));
        // Heading and URL often repeat each other. Count the better match once.
        let matched = words
            .intersection(&heading)
            .count()
            .max(words.intersection(&parent).count());
        let coverage = 2.0 * matched as f64 / words.len().max(1) as f64;
        let mut agreement = 0.0_f64;
        if multi {
            for &(j, other) in &docs {
                if other == page && i != j {
                    agreement += 1.0 / (1.0 + j as f64 / 5.0);
                }
            }
        }
        let score = -((i + 1) as f64).log2()
            + (coverage + (1.0 + agreement).log2()) / (1.0 + i as f64 / 5.0)
            + if exact || qualified { 3.0 } else { 0.0 }
            + 1.5 * (1.0 + f64::from(voters[page].count_ones())).log2();
        // Preserve identifier spelling before comparing punctuation-free labels.
        // The class SomeType is a stronger match than a guide titled Some Type.
        let literal = hit
            .signature
            .trim_matches('`')
            .replace(r"\_", "_")
            .eq_ignore_ascii_case(query.trim())
            || percent_decode_str(anchor)
                .decode_utf8_lossy()
                .eq_ignore_ascii_case(query.trim());
        let priority = if multi {
            0
        } else if literal {
            2
        } else if exact {
            1
        } else {
            0
        };
        scores.push((priority, score, i));
    }

    // Selection over a bounded set of doc slots keeps code and the tail fixed.
    // Move the matching score with each record. Never clone the bodies.
    for to in 0..docs.len() {
        let mut best = to;
        for j in to + 1..docs.len() {
            let (exact, score, slot) = scores[j];
            let (other_exact, other_score, other_slot) = scores[best];
            if exact
                .cmp(&other_exact)
                .then_with(|| score.total_cmp(&other_score))
                .then_with(|| other_slot.cmp(&slot))
                .is_gt()
            {
                best = j;
            }
        }
        hits.swap(docs[to].0, docs[best].0);
        scores.swap(to, best);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(path: &str, heading: &str) -> SearchHit {
        let url = format!("https://example.org/docs/{path}");
        SearchHit {
            body: None,
            handle: crate::records::Handle::new("doc", "site", &url, heading, ""),
            repo: "site".into(),
            path: path.into(),
            lang: "doc".into(),
            signature: heading.into(),
            url,
            snippet: String::new(),
            truncated: false,
            retrieve: String::new(),
        }
    }

    #[test]
    fn literal_name_beats_a_similarly_named_guide() {
        let mut hits = vec![
            doc("guide#some-type", "Some Type"),
            doc("api#sometype", "SomeType"),
        ];
        rerank("SomeType", &mut hits);
        assert_eq!(hits[0].signature, "SomeType");
    }
    #[test]
    fn exact_identifier_moves_only_in_doc_slots_within_window() {
        let mut hits: Vec<_> = (0..21).map(|i| doc(&i.to_string(), "Other")).collect();
        hits[0].handle.kind = "code".into();
        hits[19] = doc("reference#read%5Fvalue", "Reference");
        hits[20] = doc("tail", "read_value");
        rerank("read_value", &mut hits);
        assert_eq!(hits[0].path, "0");
        assert_eq!(hits[1].path, "reference#read%5Fvalue");
        assert_eq!(hits[2].path, "1");
        assert_eq!(hits[20].path, "tail");
    }

    #[test]
    fn repeated_links_and_same_page_links_cannot_multiply_votes() {
        let mut hits = vec![
            doc("start#a", "Start"),
            doc("start#b", "More"),
            doc("end", "End"),
        ];
        hits[0].snippet = "[next](/end) [again](/end#more) [self](#b)".into();
        hits[1].snippet = "[same page](end)".into();
        let pages = vec![
            Url::parse("https://example.org/docs/start").unwrap(),
            Url::parse("https://example.org/docs/end").unwrap(),
        ];
        assert_eq!(votes(&hits, &[(0, 0), (1, 0), (2, 1)], &pages), vec![0, 1]);
        rerank("unrelated", &mut hits);
        assert_eq!(hits[0].path, "start#a");
        hits.retain(|h| h.path != "start#b");
        rerank("unrelated", &mut hits);
        assert_eq!(hits[0].path, "end");
    }

    #[test]
    fn avoid_suffix_votes_when_multiple_mirrors_match() {
        let pages = [
            "https://example.org/docs/a",
            "https://example.org/docs/b",
            "https://example.org/v2/b",
        ]
        .map(|s| Url::parse(s).unwrap());
        assert_eq!(destination(&pages[0], "/b", &pages), None);
        assert_eq!(destination(&pages[0], "b", &pages), Some(1));
        assert_eq!(destination(&pages[0], "//other.example/b", &pages), None);
    }

    #[test]
    fn title_and_sibling_evidence_can_promote_a_section() {
        let mut hits = vec![
            doc("intro", "Start"),
            doc("core#one", "Parsing records"),
            doc("core#two", "Examples"),
        ];
        rerank("parse records", &mut hits);
        assert_eq!(hits[0].path, "core#one");
        assert_eq!(hits[1].path, "intro");
    }
}
