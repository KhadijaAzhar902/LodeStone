//! Hierarchical Navigable Small World graph (Malkov & Yashunin, 2016).
//!
//! Every point is a node on layer 0; a geometrically shrinking random subset also lives on
//! higher layers. A search descends greedily from the sparse top layer and then runs a best-first
//! search with a candidate list of size `ef` on layer 0. Neighbours are chosen with the paper's
//! heuristic, which keeps links that point in different directions instead of just the closest
//! ones; that keeps the graph navigable on clustered data.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::io::{self, Read, Write};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::codec::{get_u8, get_u32, get_u64, put_u8, put_u32, put_u64};
use crate::distance::Metric;
use crate::vectors::Vectors;

const MAX_LEVEL: usize = 16;

/// Index build parameters, fixed when a collection is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HnswParams {
    /// Links per node on the upper layers; layer 0 allows twice as many.
    pub m: usize,
    /// Candidate list size while inserting. Higher builds a better graph, more slowly.
    pub ef_construction: usize,
}

impl Default for HnswParams {
    fn default() -> Self {
        Self { m: 16, ef_construction: 200 }
    }
}

impl HnswParams {
    pub fn validate(&self) -> Result<(), String> {
        if !(2..=128).contains(&self.m) {
            return Err(format!("hnsw.m must be between 2 and 128, got {}", self.m));
        }
        if !(self.m..=4096).contains(&self.ef_construction) {
            return Err(format!(
                "hnsw.ef_construction must be between m ({}) and 4096, got {}",
                self.m, self.ef_construction
            ));
        }
        Ok(())
    }
}

/// A node and its distance to the query; ordered by distance, then id.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Neighbor {
    pub distance: f32,
    pub id: u32,
}

impl Eq for Neighbor {}

impl Ord for Neighbor {
    fn cmp(&self, other: &Self) -> Ordering {
        self.distance.total_cmp(&other.distance).then(self.id.cmp(&other.id))
    }
}

impl PartialOrd for Neighbor {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Marks visited nodes without clearing an array for every search: a mark counts only if it
/// equals the current epoch.
#[derive(Debug, Default)]
struct Visited {
    marks: Vec<u32>,
    epoch: u32,
}

impl Visited {
    fn reset(&mut self, n: usize) {
        if self.marks.len() < n {
            self.marks.resize(n, 0);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.marks.fill(0);
            self.epoch = 1;
        }
    }

    #[inline]
    fn insert(&mut self, i: u32) -> bool {
        let mark = &mut self.marks[i as usize];
        if *mark == self.epoch {
            false
        } else {
            *mark = self.epoch;
            true
        }
    }
}

/// Visited lists reused across concurrent searches.
#[derive(Debug, Default)]
struct VisitedPool(Mutex<Vec<Visited>>);

impl VisitedPool {
    fn take(&self, n: usize) -> Visited {
        let mut v = self.0.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default();
        v.reset(n);
        v
    }

    fn put(&self, v: Visited) {
        let mut pool = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < 64 {
            pool.push(v);
        }
    }
}

/// Predicate deciding whether a node may appear in the results (not deleted, matches a filter).
pub type Accept<'a> = &'a dyn Fn(u32) -> bool;

#[derive(Debug)]
pub struct Hnsw {
    params: HnswParams,
    metric: Metric,
    /// links[node][layer]: neighbours of `node` on `layer`; a node has `level + 1` lists.
    links: Vec<Vec<Vec<u32>>>,
    entry: Option<u32>,
    max_level: usize,
    rng: u64,
    visited: VisitedPool,
}

impl Hnsw {
    pub fn new(params: HnswParams, metric: Metric) -> Self {
        Self {
            params,
            metric,
            links: Vec::new(),
            entry: None,
            max_level: 0,
            rng: 0x9E37_79B9_7F4A_7C15,
            visited: VisitedPool::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.links.len()
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    /// Approximate heap memory of the graph: link lists and their bookkeeping.
    pub fn memory_bytes(&self) -> usize {
        let per_list = size_of::<Vec<u32>>();
        self.links
            .iter()
            .map(|node| per_list + node.iter().map(|l| per_list + l.capacity() * 4).sum::<usize>())
            .sum()
    }

    fn max_links(&self, layer: usize) -> usize {
        if layer == 0 { self.params.m * 2 } else { self.params.m }
    }

    fn random_level(&mut self) -> usize {
        // splitmix64: deterministic, so a rebuilt index has the same shape.
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let uniform = ((z >> 11) as f64 + 1.0) / (1u64 << 53) as f64; // (0, 1]
        let mult = 1.0 / (self.params.m as f64).ln();
        ((-uniform.ln() * mult) as usize).min(MAX_LEVEL)
    }

    #[inline]
    fn dist(&self, vectors: &Vectors, q: &[f32], node: u32) -> f32 {
        self.metric.distance(q, vectors.get(node))
    }

    fn greedy(&self, vectors: &Vectors, q: &[f32], mut cur: Neighbor, layer: usize) -> Neighbor {
        loop {
            let mut moved = false;
            for &nb in &self.links[cur.id as usize][layer] {
                let d = self.dist(vectors, q, nb);
                if d < cur.distance {
                    cur = Neighbor { distance: d, id: nb };
                    moved = true;
                }
            }
            if !moved {
                return cur;
            }
        }
    }

    /// Best-first search on one layer. Only nodes passing `accept` enter the results, but all
    /// nodes are traversed, so rejected regions do not cut the graph apart.
    #[allow(clippy::too_many_arguments)]
    fn search_layer(
        &self,
        vectors: &Vectors,
        q: &[f32],
        entries: &[Neighbor],
        ef: usize,
        layer: usize,
        accept: Option<Accept<'_>>,
        visited: &mut Visited,
    ) -> Vec<Neighbor> {
        let ok = |id: u32| accept.is_none_or(|f| f(id));
        let mut candidates: BinaryHeap<Reverse<Neighbor>> = BinaryHeap::new();
        let mut results: BinaryHeap<Neighbor> = BinaryHeap::new();
        for &e in entries {
            if visited.insert(e.id) {
                candidates.push(Reverse(e));
                if ok(e.id) {
                    results.push(e);
                }
            }
        }
        while results.len() > ef {
            results.pop();
        }
        while let Some(Reverse(c)) = candidates.pop() {
            if results.len() >= ef && results.peek().is_some_and(|w| c.distance > w.distance) {
                break;
            }
            for &nb in &self.links[c.id as usize][layer] {
                if !visited.insert(nb) {
                    continue;
                }
                let d = self.dist(vectors, q, nb);
                if results.len() < ef || results.peek().is_some_and(|w| d < w.distance) {
                    let n = Neighbor { distance: d, id: nb };
                    candidates.push(Reverse(n));
                    if ok(nb) {
                        results.push(n);
                        if results.len() > ef {
                            results.pop();
                        }
                    }
                }
            }
        }
        results.into_sorted_vec()
    }

    /// The paper's neighbour heuristic: keep a candidate only if it is closer to the base point
    /// than to every neighbour already kept; fill up with the closest pruned ones.
    fn select(&self, vectors: &Vectors, sorted: &[Neighbor], m: usize) -> Vec<u32> {
        let mut kept: Vec<Neighbor> = Vec::with_capacity(m);
        let mut pruned = Vec::new();
        for &c in sorted {
            if kept.len() >= m {
                break;
            }
            let v = vectors.get(c.id);
            if kept.iter().all(|k| self.metric.distance(v, vectors.get(k.id)) > c.distance) {
                kept.push(c);
            } else {
                pruned.push(c);
            }
        }
        kept.extend(pruned.into_iter().take(m.saturating_sub(kept.len())));
        kept.into_iter().map(|n| n.id).collect()
    }

    fn shrink(&mut self, vectors: &Vectors, node: u32, layer: usize) {
        let base = vectors.get(node);
        let mut cands: Vec<Neighbor> = self.links[node as usize][layer]
            .iter()
            .map(|&id| Neighbor { distance: self.metric.distance(base, vectors.get(id)), id })
            .collect();
        cands.sort();
        let kept = self.select(vectors, &cands, self.max_links(layer));
        self.links[node as usize][layer] = kept;
    }

    /// Adds the next node. Nodes must be inserted in offset order: `node == self.len()`.
    pub fn insert(&mut self, vectors: &Vectors, node: u32) {
        assert_eq!(node as usize, self.links.len(), "HNSW nodes are inserted in order");
        let level = self.random_level();
        self.links.push(vec![Vec::new(); level + 1]);
        let Some(entry) = self.entry else {
            self.entry = Some(node);
            self.max_level = level;
            return;
        };
        let q = vectors.get(node);
        let mut ep = Neighbor { distance: self.dist(vectors, q, entry), id: entry };
        for layer in (level + 1..=self.max_level).rev() {
            ep = self.greedy(vectors, q, ep, layer);
        }
        let n = self.links.len();
        let mut visited = self.visited.take(n);
        let mut entries = vec![ep];
        for layer in (0..=level.min(self.max_level)).rev() {
            visited.reset(n);
            let cands = self.search_layer(
                vectors,
                q,
                &entries,
                self.params.ef_construction,
                layer,
                None,
                &mut visited,
            );
            let selected = self.select(vectors, &cands, self.params.m);
            for &nb in &selected {
                self.links[nb as usize][layer].push(node);
                if self.links[nb as usize][layer].len() > self.max_links(layer) {
                    self.shrink(vectors, nb, layer);
                }
            }
            self.links[node as usize][layer] = selected;
            entries = cands;
        }
        self.visited.put(visited);
        if level > self.max_level {
            self.max_level = level;
            self.entry = Some(node);
        }
    }

    /// The `k` closest accepted nodes, closest first. `ef` (at least `k`) trades speed for recall.
    pub fn search(
        &self,
        vectors: &Vectors,
        q: &[f32],
        k: usize,
        ef: usize,
        accept: Option<Accept<'_>>,
    ) -> Vec<Neighbor> {
        let Some(entry) = self.entry else {
            return Vec::new();
        };
        let mut ep = Neighbor { distance: self.dist(vectors, q, entry), id: entry };
        for layer in (1..=self.max_level).rev() {
            ep = self.greedy(vectors, q, ep, layer);
        }
        let mut visited = self.visited.take(self.links.len());
        let mut found = self.search_layer(vectors, q, &[ep], ef.max(k), 0, accept, &mut visited);
        self.visited.put(visited);
        found.truncate(k);
        found
    }

    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        put_u32(w, self.entry.unwrap_or(u32::MAX))?;
        put_u32(w, self.max_level as u32)?;
        put_u64(w, self.rng)?;
        put_u32(w, self.links.len() as u32)?;
        for node in &self.links {
            put_u8(w, (node.len() - 1) as u8)?;
            for layer in node {
                put_u32(w, layer.len() as u32)?;
                for &id in layer {
                    put_u32(w, id)?;
                }
            }
        }
        Ok(())
    }

    pub fn read_from(r: &mut impl Read, params: HnswParams, metric: Metric) -> io::Result<Self> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("HNSW graph: {what}"));
        let entry = get_u32(r)?;
        let max_level = get_u32(r)? as usize;
        let rng = get_u64(r)?;
        let n = get_u32(r)? as usize;
        if max_level > MAX_LEVEL {
            return Err(bad("level out of range"));
        }
        let mut links = Vec::with_capacity(n);
        for _ in 0..n {
            let level = get_u8(r)? as usize;
            if level > max_level {
                return Err(bad("node level above the top level"));
            }
            let mut node = Vec::with_capacity(level + 1);
            for layer in 0..=level {
                let count = get_u32(r)? as usize;
                if count > params.m * 2 + 1 || (layer > 0 && count > params.m + 1) {
                    return Err(bad("too many links"));
                }
                let mut ids = Vec::with_capacity(count);
                for _ in 0..count {
                    let id = get_u32(r)?;
                    if id as usize >= n {
                        return Err(bad("link to a missing node"));
                    }
                    ids.push(id);
                }
                node.push(ids);
            }
            links.push(node);
        }
        let entry = if entry == u32::MAX { None } else { Some(entry) };
        if entry.is_some_and(|e| e as usize >= n) || (entry.is_none() && n > 0) {
            return Err(bad("bad entry point"));
        }
        Ok(Self { params, metric, links, entry, max_level, rng, visited: VisitedPool::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random vectors in a few clusters, so the graph has structure to learn.
    pub(crate) fn clustered(n: usize, dim: usize, seed: u64) -> Vec<Vec<f32>> {
        let mut s = seed;
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        };
        let centers: Vec<Vec<f32>> = (0..8).map(|_| (0..dim).map(|_| next() * 4.0).collect()).collect();
        (0..n).map(|i| centers[i % centers.len()].iter().map(|c| c + next()).collect()).collect()
    }

    fn build(data: &[Vec<f32>], metric: Metric) -> (Vectors, Hnsw) {
        let mut vectors = Vectors::new(data[0].len());
        let mut index = Hnsw::new(HnswParams { m: 12, ef_construction: 100 }, metric);
        for v in data {
            let mut v = v.clone();
            assert!(metric.prepare(&mut v));
            let id = vectors.push(&v);
            index.insert(&vectors, id);
        }
        (vectors, index)
    }

    fn exact(vectors: &Vectors, metric: Metric, q: &[f32], k: usize) -> Vec<u32> {
        let mut all: Vec<Neighbor> = (0..vectors.len() as u32)
            .map(|id| Neighbor { distance: metric.distance(q, vectors.get(id)), id })
            .collect();
        all.sort();
        all.into_iter().take(k).map(|n| n.id).collect()
    }

    fn recall(metric: Metric) -> f64 {
        // Queries come from the same distribution as the data, as real queries do.
        let all = clustered(3100, 24, 7);
        let (data, queries) = all.split_at(3000);
        let (vectors, index) = build(data, metric);
        let mut hits = 0;
        for q in queries {
            let mut q = q.clone();
            metric.prepare(&mut q);
            let truth = exact(&vectors, metric, &q, 10);
            let got: Vec<u32> = index.search(&vectors, &q, 10, 32, None).iter().map(|n| n.id).collect();
            hits += got.iter().filter(|id| truth.contains(id)).count();
        }
        hits as f64 / 1000.0
    }

    #[test]
    fn recall_is_high_for_every_metric() {
        for metric in [Metric::Cosine, Metric::Dot, Metric::L2] {
            let r = recall(metric);
            assert!(r >= 0.95, "{metric:?} recall@10 = {r}");
        }
    }

    #[test]
    fn results_are_sorted_and_respect_accept() {
        let data = clustered(500, 8, 3);
        let (vectors, index) = build(&data, Metric::L2);
        let even = |id: u32| id % 2 == 0;
        let found = index.search(&vectors, vectors.get(10), 20, 50, Some(&even));
        assert_eq!(found.len(), 20);
        assert!(found.iter().all(|n| n.id % 2 == 0));
        assert!(found.windows(2).all(|w| w[0].distance <= w[1].distance));
        assert_eq!(index.search(&vectors, vectors.get(10), 1, 10, None)[0].id, 10);
    }

    #[test]
    fn link_lists_stay_within_bounds() {
        let data = clustered(2000, 8, 5);
        let (_, index) = build(&data, Metric::L2);
        // At least one list per node plus a few links each.
        assert!(index.memory_bytes() > 2000 * (size_of::<Vec<u32>>() * 2 + 4 * 4));
        for node in &index.links {
            for (layer, ids) in node.iter().enumerate() {
                assert!(ids.len() <= index.max_links(layer));
            }
        }
    }

    #[test]
    fn empty_and_single_node() {
        let mut vectors = Vectors::new(2);
        let mut index = Hnsw::new(HnswParams::default(), Metric::L2);
        assert!(index.search(&vectors, &[0.0, 0.0], 5, 10, None).is_empty());
        let id = vectors.push(&[1.0, 1.0]);
        index.insert(&vectors, id);
        assert_eq!(index.search(&vectors, &[0.0, 0.0], 5, 10, None).len(), 1);
    }

    #[test]
    fn serialization_round_trip_gives_identical_results() {
        let data = clustered(800, 16, 11);
        let (vectors, index) = build(&data, Metric::Cosine);
        let mut buf = Vec::new();
        index.write_to(&mut buf).unwrap();
        let back = Hnsw::read_from(&mut buf.as_slice(), index.params, Metric::Cosine).unwrap();
        for i in [0u32, 17, 400] {
            let a = index.search(&vectors, vectors.get(i), 10, 40, None);
            let b = back.search(&vectors, vectors.get(i), 10, 40, None);
            assert_eq!(a, b);
        }
        buf[20] = 0xFF; // corrupt a link count or id
        assert!(Hnsw::read_from(&mut buf.as_slice(), index.params, Metric::Cosine).is_err());
    }

    #[test]
    fn params_are_validated() {
        assert!(HnswParams::default().validate().is_ok());
        assert!(HnswParams { m: 1, ef_construction: 100 }.validate().is_err());
        assert!(HnswParams { m: 16, ef_construction: 8 }.validate().is_err());
    }
}
