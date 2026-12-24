//! Fuzzy matching for the command palette: the letters of the query must appear in
//! order; matches at the start of words and runs of letters score higher.

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub score: i32,
    /// Byte offsets of the matched characters, for highlighting.
    pub positions: Vec<usize>,
}

const WORD_START: i32 = 12;
const CONSECUTIVE: i32 = 14;
const GAP: i32 = -1;

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Match `query` against `text`, ignoring case. Spaces in the query separate terms that
/// may appear in any order. `None` if some term isn't there.
pub fn find(query: &str, text: &str) -> Option<Match> {
    let mut total = Match { score: 0, positions: Vec::new() };
    for term in query.split_whitespace() {
        let m = find_term(term, text)?;
        total.score += m.score;
        total.positions.extend(m.positions);
    }
    total.positions.sort_unstable();
    total.positions.dedup();
    // Among equals, prefer the shorter text.
    total.score -= text.chars().count() as i32 / 8;
    Some(total)
}

/// The best alignment of `term` in `text`, by dynamic programming over (term, text).
fn find_term(term: &str, text: &str) -> Option<Match> {
    let term: Vec<char> = term.chars().map(lower).collect();
    let hay: Vec<(usize, char)> = text.char_indices().collect();
    let (n, m) = (term.len(), hay.len());
    if n == 0 || n > m || n > 64 || m > 512 {
        return (n == 0).then(|| Match { score: 0, positions: Vec::new() });
    }
    let bonus = |j: usize| {
        let prev = j.checked_sub(1).map(|p| hay[p].1);
        let start = prev.is_none_or(|p| !p.is_alphanumeric() || (p.is_lowercase() && hay[j].1.is_uppercase()));
        if start { WORD_START } else { 0 }
    };
    const NONE: i32 = i32::MIN / 2;
    // best[i][j]: best score with term[i] placed exactly at hay[j]; from: where term[i-1] was.
    let mut best = vec![vec![NONE; m]; n];
    let mut from = vec![vec![0usize; m]; n];
    for i in 0..n {
        // Best score of the previous letter anywhere before j, paying for the gap.
        let (mut open, mut open_at) = (NONE, 0);
        for j in 0..m {
            if i > 0 && j > 0 {
                open += GAP;
                if best[i - 1][j - 1] > open {
                    (open, open_at) = (best[i - 1][j - 1], j - 1);
                }
            }
            if lower(hay[j].1) != term[i] {
                continue;
            }
            if i == 0 {
                best[0][j] = bonus(j) - (j as i32 / 4).min(5);
                continue;
            }
            if j == 0 {
                continue;
            }
            let run = best[i - 1][j - 1] + CONSECUTIVE;
            let (score, at) = if run >= open { (run, j - 1) } else { (open, open_at) };
            if score > NONE / 2 {
                best[i][j] = score + bonus(j);
                from[i][j] = at;
            }
        }
    }
    let (mut j, score) = best[n - 1].iter().copied().enumerate().max_by_key(|&(j, s)| (s, std::cmp::Reverse(j)))?;
    if score <= NONE / 2 {
        return None;
    }
    let mut positions = vec![0; n];
    for i in (0..n).rev() {
        positions[i] = hay[j].0;
        j = from[i][j];
    }
    Some(Match { score, positions })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(q: &str, t: &str) -> Option<String> {
        let m = find(q, t)?;
        Some(
            t.char_indices()
                .map(|(i, c)| if m.positions.contains(&i) { c.to_uppercase().next().unwrap() } else { c })
                .collect(),
        )
    }

    fn ranked<'a>(q: &str, all: &[&'a str]) -> Vec<&'a str> {
        let mut v: Vec<_> = all.iter().filter_map(|t| Some((find(q, t)?.score, *t))).collect();
        v.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        v.into_iter().map(|(_, t)| t).collect()
    }

    #[test]
    fn matches_letters_in_order() {
        assert_eq!(marked("spr", "split right").as_deref(), Some("SPlit Right"));
        assert_eq!(marked("nt", "new tab").as_deref(), Some("New Tab"));
        assert_eq!(marked("TAB", "new tab").as_deref(), Some("new TAB"));
        assert_eq!(marked("right split", "split right").as_deref(), Some("SPLIT RIGHT"));
        assert_eq!(marked("xyz", "split right"), None);
        assert_eq!(marked("tn", "nt"), None, "order matters inside a term");
        assert_eq!(marked("", "anything").as_deref(), Some("anything"));
        assert_eq!(marked("são", "ir para São Paulo").as_deref(), Some("ir para SÃO Paulo"));
    }

    #[test]
    fn better_matches_rank_first() {
        assert_eq!(ranked("tab", &["set a big thing", "stable", "new tab"])[0], "new tab");
        assert_eq!(ranked("set", &["Reset the text size", "Settings"])[0], "Settings");
        assert_eq!(ranked("cp", &["escape", "Command palette", "copy"])[0], "Command palette");
        assert_eq!(ranked("acc", &["~/projects/accela", "~/a/c/c-tools"])[0], "~/projects/accela");
    }

    #[test]
    fn hostile_lengths_are_fine() {
        assert_eq!(find(&"a".repeat(1000), &"a".repeat(2000)), None);
        assert!(find("a", &"b".repeat(511)).is_none());
        assert!(find("b", "").is_none());
    }
}
