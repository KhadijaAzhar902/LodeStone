//! Keyword search with BM25 over one text field of the payload.

use std::collections::HashMap;

use crate::hnsw::Neighbor;

const K1: f32 = 1.2;
const B: f32 = 0.75;

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "of", "on", "or",
    "that", "the", "this", "to", "was", "were", "with",
];

/// Lowercased alphanumeric tokens without common English stopwords.
pub fn tokenize(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .filter(|t| !STOPWORDS.contains(&t.as_str()))
}

/// Inverted index from term to (point offset, term frequency).
#[derive(Debug, Default, Clone)]
pub struct TextIndex {
    postings: HashMap<String, Vec<(u32, u32)>>,
    doc_len: Vec<u32>,
    live_docs: usize,
    live_len: u64,
}

impl TextIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Indexes `text` for the point at `offset`; offsets must be added in increasing order.
    pub fn add(&mut self, offset: u32, text: &str) {
        if self.doc_len.len() <= offset as usize {
            self.doc_len.resize(offset as usize + 1, 0);
        }
        let mut tf: HashMap<String, u32> = HashMap::new();
        let mut len = 0u32;
        for token in tokenize(text) {
            *tf.entry(token).or_default() += 1;
            len += 1;
        }
        if len == 0 {
            return;
        }
        for (term, count) in tf {
            self.postings.entry(term).or_default().push((offset, count));
        }
        self.doc_len[offset as usize] = len;
        self.live_docs += 1;
        self.live_len += u64::from(len);
    }

    /// Forgets the point's length for scoring; its postings are skipped through `deleted`.
    pub fn remove(&mut self, offset: u32) {
        if let Some(len) = self.doc_len.get_mut(offset as usize).filter(|l| **l > 0) {
            self.live_docs -= 1;
            self.live_len -= u64::from(*len);
            *len = 0;
        }
    }

    pub fn docs(&self) -> usize {
        self.live_docs
    }

    /// The `k` best accepted points for `query`, best first. The distance is the negative BM25
    /// score, so results sort like vector results.
    pub fn search(&self, query: &str, k: usize, accept: &dyn Fn(u32) -> bool) -> Vec<Neighbor> {
        if self.live_docs == 0 || k == 0 {
            return Vec::new();
        }
        let n = self.live_docs as f32;
        let avg_len = self.live_len as f32 / n;
        let mut terms: Vec<String> = tokenize(query).collect();
        terms.sort();
        terms.dedup();
        let mut scores: HashMap<u32, f32> = HashMap::new();
        for term in &terms {
            let Some(list) = self.postings.get(term) else { continue };
            // Document frequency over points that still exist, so deletions do not skew idf.
            let live: Vec<&(u32, u32)> = list.iter().filter(|(o, _)| self.doc_len[*o as usize] > 0).collect();
            if live.is_empty() {
                continue;
            }
            let df = live.len() as f32;
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            for &&(offset, tf) in &live {
                if !accept(offset) {
                    continue;
                }
                let tf = tf as f32;
                let len = self.doc_len[offset as usize] as f32;
                let s = idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * len / avg_len));
                *scores.entry(offset).or_default() += s;
            }
        }
        let mut hits: Vec<Neighbor> =
            scores.into_iter().map(|(id, s)| Neighbor { distance: -s, id }).collect();
        hits.sort();
        hits.truncate(k);
        hits
    }
}

/// Reciprocal rank fusion: combines ranked lists without comparing their scores.
/// Each list contributes `1 / (60 + rank)` for every id it contains.
pub fn reciprocal_rank_fusion(lists: &[&[u32]], k: usize) -> Vec<(u32, f32)> {
    const C: f32 = 60.0;
    let mut scores: HashMap<u32, f32> = HashMap::new();
    for list in lists {
        for (rank, id) in list.iter().enumerate() {
            *scores.entry(*id).or_default() += 1.0 / (C + rank as f32 + 1.0);
        }
    }
    let mut fused: Vec<(u32, f32)> = scores.into_iter().collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    fused.truncate(k);
    fused
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(docs: &[&str]) -> TextIndex {
        let mut t = TextIndex::new();
        for (i, d) in docs.iter().enumerate() {
            t.add(i as u32, d);
        }
        t
    }

    #[test]
    fn tokenizer_lowercases_and_drops_stopwords() {
        let t: Vec<String> = tokenize("The Quick-brown fox, and THE dog's 2 bones").collect();
        assert_eq!(t, ["quick", "brown", "fox", "dog", "s", "2", "bones"]);
    }

    #[test]
    fn rare_terms_and_repeated_terms_rank_higher() {
        let t = index(&[
            "rust is a systems programming language",
            "python is a programming language",
            "rust rust rust: the rust book",
            "cooking pasta at home",
        ]);
        let hits = t.search("rust programming", 10, &|_| true);
        let ids: Vec<u32> = hits.iter().map(|h| h.id).collect();
        assert_eq!(ids[0], 0, "matches both terms");
        assert!(ids.contains(&2) && ids.contains(&1) && !ids.contains(&3));
        assert!(hits.windows(2).all(|w| w[0].distance <= w[1].distance));
    }

    #[test]
    fn removed_and_rejected_points_are_skipped() {
        let mut t = index(&["red apple", "green apple", "apple pie"]);
        t.remove(0);
        t.remove(0); // twice is harmless
        assert_eq!(t.docs(), 2);
        let ids: Vec<u32> = t.search("apple", 10, &|o| o != 2).iter().map(|h| h.id).collect();
        assert_eq!(ids, [1]);
    }

    #[test]
    fn empty_text_and_queries() {
        let t = index(&["", "the and of"]);
        assert_eq!(t.docs(), 0);
        assert!(t.search("anything", 5, &|_| true).is_empty());
        let t = index(&["hello world"]);
        assert!(t.search("the", 5, &|_| true).is_empty());
    }

    #[test]
    fn rrf_rewards_agreement() {
        let fused = reciprocal_rank_fusion(&[&[1, 2, 3], &[3, 1, 4]], 10);
        assert_eq!(fused[0].0, 1);
        assert_eq!(fused[1].0, 3);
        assert_eq!(fused.len(), 4);
        assert_eq!(reciprocal_rank_fusion(&[&[1, 2, 3]], 2).len(), 2);
    }
}
