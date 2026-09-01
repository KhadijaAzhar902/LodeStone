//! One collection in memory: vectors, ids, payloads, the HNSW graph and the keyword index.

use std::collections::{BinaryHeap, HashMap};
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::bitset::BitSet;
use crate::codec::{self, CrcReader, CrcWriter};
use crate::distance::Metric;
use crate::error::{Error, Result};
use crate::filter::Filter;
use crate::hnsw::{Hnsw, HnswParams, Neighbor};
use crate::text::{TextIndex, reciprocal_rank_fusion};
use crate::vectors::Vectors;

pub const MAX_DIM: usize = 4096;
pub const MAX_K: usize = 1000;
pub const DEFAULT_EF: usize = 128;
const SNAPSHOT_MAGIC: &[u8; 8] = b"LDSNAP01";
const MAX_PAYLOAD_BYTES: usize = 1 << 20;
/// Below this share of matching points a filtered search scans the matches exactly instead of
/// walking the graph, where it would visit many rejected nodes for each accepted one.
const EXACT_SCAN_SELECTIVITY: f64 = 0.03;
const SELECTIVITY_SAMPLE: usize = 512;

pub type Payload = Map<String, Value>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionConfig {
    pub dim: usize,
    pub metric: Metric,
    #[serde(default)]
    pub hnsw: HnswParams,
    /// Payload field holding text for keyword and hybrid search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_field: Option<String>,
}

impl CollectionConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_DIM).contains(&self.dim) {
            return Err(Error::Invalid(format!("dim must be between 1 and {MAX_DIM}, got {}", self.dim)));
        }
        self.hnsw.validate().map_err(Error::Invalid)?;
        if self.text_field.as_deref().is_some_and(str::is_empty) {
            return Err(Error::Invalid("text_field must not be empty".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub id: u64,
    pub vector: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Payload>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    pub vector: Vec<f32>,
    #[serde(default = "default_k")]
    pub k: usize,
    /// Candidate list size; higher is slower and more accurate. Defaults to 128.
    #[serde(default)]
    pub ef: Option<usize>,
    #[serde(default)]
    pub filter: Option<Filter>,
    /// Compare with every point instead of using the index (exact, slow; for checking recall).
    #[serde(default)]
    pub exact: bool,
    #[serde(default)]
    pub with_payload: bool,
    #[serde(default)]
    pub with_vector: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextSearchRequest {
    pub query: String,
    #[serde(default = "default_k")]
    pub k: usize,
    #[serde(default)]
    pub filter: Option<Filter>,
    #[serde(default)]
    pub with_payload: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HybridSearchRequest {
    pub vector: Vec<f32>,
    pub query: String,
    #[serde(default = "default_k")]
    pub k: usize,
    #[serde(default)]
    pub ef: Option<usize>,
    #[serde(default)]
    pub filter: Option<Filter>,
    #[serde(default)]
    pub with_payload: bool,
}

fn default_k() -> usize {
    10
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub id: u64,
    pub score: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Payload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vector: Option<Vec<f32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectionInfo {
    pub points: usize,
    /// Old versions of updated or deleted points still held until the next optimize.
    pub deleted: usize,
    pub text_documents: usize,
    /// Approximate memory of vectors, graph and ids. Payload contents and the keyword index
    /// are not counted.
    pub memory_bytes: usize,
    pub config: CollectionConfig,
}

#[derive(Debug)]
pub struct Collection {
    config: CollectionConfig,
    vectors: Vectors,
    ids: Vec<u64>,
    offsets: HashMap<u64, u32>,
    payloads: Vec<Option<Payload>>,
    deleted: BitSet,
    index: Hnsw,
    text: Option<TextIndex>,
}

fn check_k(k: usize) -> Result<()> {
    if (1..=MAX_K).contains(&k) {
        Ok(())
    } else {
        Err(Error::Invalid(format!("k must be between 1 and {MAX_K}, got {k}")))
    }
}

impl Collection {
    pub fn new(config: CollectionConfig) -> Self {
        Self {
            vectors: Vectors::new(config.dim),
            ids: Vec::new(),
            offsets: HashMap::new(),
            payloads: Vec::new(),
            deleted: BitSet::new(),
            index: Hnsw::new(config.hnsw, config.metric),
            text: config.text_field.as_ref().map(|_| TextIndex::new()),
            config,
        }
    }

    pub fn config(&self) -> &CollectionConfig {
        &self.config
    }

    pub fn len(&self) -> usize {
        self.offsets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }

    pub fn info(&self) -> CollectionInfo {
        CollectionInfo {
            points: self.offsets.len(),
            deleted: self.deleted.len(),
            text_documents: self.text.as_ref().map_or(0, TextIndex::docs),
            memory_bytes: self.memory_bytes(),
            config: self.config.clone(),
        }
    }

    fn memory_bytes(&self) -> usize {
        self.vectors.memory_bytes()
            + self.index.memory_bytes()
            + self.ids.capacity() * size_of::<u64>()
            + self.payloads.capacity() * size_of::<Option<Payload>>()
            + self.offsets.capacity() * (size_of::<(u64, u32)>() + 1)
            + self.deleted.words().len() * 8
    }

    fn check_vector(&self, id: u64, v: &[f32]) -> Result<()> {
        if v.len() != self.config.dim {
            return Err(Error::Dimension { expected: self.config.dim, got: v.len() });
        }
        if v.iter().any(|x| !x.is_finite()) {
            return Err(Error::NonFinite { id });
        }
        if self.config.metric == Metric::Cosine && v.iter().all(|x| *x == 0.0) {
            return Err(Error::ZeroVector { id });
        }
        Ok(())
    }

    /// Validates a batch without changing anything, so a batch is applied completely or not at all.
    pub fn check(&self, points: &[Point]) -> Result<()> {
        for p in points {
            self.check_vector(p.id, &p.vector)?;
            if let Some(payload) = &p.payload {
                let size = serde_json::to_vec(payload)?.len();
                if size > MAX_PAYLOAD_BYTES {
                    return Err(Error::Invalid(format!(
                        "payload of point {} is {size} bytes; the limit is {MAX_PAYLOAD_BYTES}",
                        p.id
                    )));
                }
            }
        }
        Ok(())
    }

    fn remove_offset(&mut self, offset: u32) {
        self.deleted.insert(offset);
        self.payloads[offset as usize] = None;
        if let Some(t) = &mut self.text {
            t.remove(offset);
        }
    }

    /// Inserts or replaces points. Call [`Collection::check`] first; this assumes valid input.
    pub fn apply_upsert(&mut self, points: &[Point]) {
        let mut v = Vec::with_capacity(self.config.dim);
        for p in points {
            if let Some(old) = self.offsets.get(&p.id).copied() {
                self.remove_offset(old);
            }
            v.clear();
            v.extend_from_slice(&p.vector);
            let prepared = self.config.metric.prepare(&mut v);
            debug_assert!(prepared, "apply_upsert called with an unchecked vector");
            let offset = self.vectors.push(&v);
            self.ids.push(p.id);
            self.payloads.push(p.payload.clone());
            self.offsets.insert(p.id, offset);
            self.index.insert(&self.vectors, offset);
            if let (Some(t), Some(field)) = (&mut self.text, &self.config.text_field) {
                if let Some(Value::String(s)) = p.payload.as_ref().and_then(|p| p.get(field)) {
                    t.add(offset, s);
                }
            }
        }
    }

    /// Deletes points; returns how many existed.
    pub fn apply_delete(&mut self, ids: &[u64]) -> usize {
        let mut n = 0;
        for id in ids {
            if let Some(offset) = self.offsets.remove(id) {
                self.remove_offset(offset);
                n += 1;
            }
        }
        n
    }

    pub fn get(&self, id: u64) -> Option<Point> {
        let offset = *self.offsets.get(&id)?;
        Some(Point {
            id,
            vector: self.vectors.get(offset).to_vec(),
            payload: self.payloads[offset as usize].clone(),
        })
    }

    /// All live points in storage order, for rebuilding the collection.
    pub fn live_points(&self) -> Vec<Point> {
        (0..self.ids.len() as u32)
            .filter(|o| !self.deleted.contains(*o))
            .map(|o| Point {
                id: self.ids[o as usize],
                vector: self.vectors.get(o).to_vec(),
                payload: self.payloads[o as usize].clone(),
            })
            .collect()
    }

    fn hit(&self, n: Neighbor, score: f32, with_payload: bool, with_vector: bool) -> Hit {
        Hit {
            id: self.ids[n.id as usize],
            score,
            payload: if with_payload { self.payloads[n.id as usize].clone() } else { None },
            vector: with_vector.then(|| self.vectors.get(n.id).to_vec()),
        }
    }

    fn prepare_query(&self, vector: &[f32]) -> Result<Vec<f32>> {
        if vector.len() != self.config.dim {
            return Err(Error::Dimension { expected: self.config.dim, got: vector.len() });
        }
        if vector.iter().any(|x| !x.is_finite()) {
            return Err(Error::Invalid("query vector contains a value that is not a finite number".into()));
        }
        let mut q = vector.to_vec();
        if !self.config.metric.prepare(&mut q) {
            return Err(Error::Invalid(
                "query vector is all zeros and cannot be used with cosine distance".into(),
            ));
        }
        Ok(q)
    }

    fn matches(&self, offset: u32, filter: Option<&Filter>) -> bool {
        !self.deleted.contains(offset)
            && filter
                .is_none_or(|f| f.matches(self.ids[offset as usize], self.payloads[offset as usize].as_ref()))
    }

    /// Share of live points matching the filter, estimated from an evenly spaced sample.
    fn selectivity(&self, filter: &Filter) -> f64 {
        let total = self.ids.len();
        let step = (total / SELECTIVITY_SAMPLE).max(1);
        let (mut seen, mut hit) = (0usize, 0usize);
        for o in (0..total).step_by(step) {
            if self.deleted.contains(o as u32) {
                continue;
            }
            seen += 1;
            if filter.matches(self.ids[o], self.payloads[o].as_ref()) {
                hit += 1;
            }
        }
        if seen == 0 { 0.0 } else { hit as f64 / seen as f64 }
    }

    fn exact_scan(&self, q: &[f32], k: usize, filter: Option<&Filter>) -> Vec<Neighbor> {
        let mut heap: BinaryHeap<Neighbor> = BinaryHeap::with_capacity(k + 1);
        for o in 0..self.ids.len() as u32 {
            if !self.matches(o, filter) {
                continue;
            }
            let n = Neighbor { distance: self.config.metric.distance(q, self.vectors.get(o)), id: o };
            if heap.len() < k {
                heap.push(n);
            } else if heap.peek().is_some_and(|w| n < *w) {
                heap.pop();
                heap.push(n);
            }
        }
        heap.into_sorted_vec()
    }

    fn nearest(&self, q: &[f32], k: usize, ef: usize, filter: Option<&Filter>, exact: bool) -> Vec<Neighbor> {
        if exact {
            return self.exact_scan(q, k, filter);
        }
        match filter.filter(|f| !f.is_empty()) {
            None if self.deleted.is_empty() => self.index.search(&self.vectors, q, k, ef, None),
            None => self.index.search(&self.vectors, q, k, ef, Some(&|o| !self.deleted.contains(o))),
            Some(f) => {
                let share = self.selectivity(f);
                if share < EXACT_SCAN_SELECTIVITY {
                    self.exact_scan(q, k, Some(f))
                } else {
                    // Fewer matches per visited node: widen the candidate list accordingly.
                    let ef = ((ef as f64 / share).ceil() as usize).min(ef * 8);
                    self.index.search(&self.vectors, q, k, ef, Some(&|o| self.matches(o, Some(f))))
                }
            }
        }
    }

    pub fn search(&self, req: &SearchRequest) -> Result<Vec<Hit>> {
        check_k(req.k)?;
        let q = self.prepare_query(&req.vector)?;
        let ef = req.ef.unwrap_or(DEFAULT_EF).clamp(req.k, 4096);
        let metric = self.config.metric;
        Ok(self
            .nearest(&q, req.k, ef, req.filter.as_ref(), req.exact)
            .into_iter()
            .map(|n| self.hit(n, metric.score(n.distance), req.with_payload, req.with_vector))
            .collect())
    }

    fn text_hits(&self, query: &str, k: usize, filter: Option<&Filter>) -> Result<Vec<Neighbor>> {
        let text = self.text.as_ref().ok_or(Error::NoTextIndex)?;
        Ok(text.search(query, k, &|o| self.matches(o, filter)))
    }

    pub fn text_search(&self, req: &TextSearchRequest) -> Result<Vec<Hit>> {
        check_k(req.k)?;
        Ok(self
            .text_hits(&req.query, req.k, req.filter.as_ref())?
            .into_iter()
            .map(|n| self.hit(n, -n.distance, req.with_payload, false))
            .collect())
    }

    /// Vector and keyword results combined with reciprocal rank fusion.
    pub fn hybrid_search(&self, req: &HybridSearchRequest) -> Result<Vec<Hit>> {
        check_k(req.k)?;
        let depth = (req.k * 4).max(40);
        let q = self.prepare_query(&req.vector)?;
        let ef = req.ef.unwrap_or(DEFAULT_EF).clamp(depth, 4096);
        let by_vector: Vec<u32> =
            self.nearest(&q, depth, ef, req.filter.as_ref(), false).iter().map(|n| n.id).collect();
        let by_text: Vec<u32> =
            self.text_hits(&req.query, depth, req.filter.as_ref())?.iter().map(|n| n.id).collect();
        Ok(reciprocal_rank_fusion(&[&by_vector, &by_text], req.k)
            .into_iter()
            .map(|(o, score)| self.hit(Neighbor { distance: 0.0, id: o }, score, req.with_payload, false))
            .collect())
    }

    /// Writes the whole collection, tagged with the last applied sequence number.
    pub fn write_snapshot(&self, w: impl Write, seq: u64) -> io::Result<()> {
        let mut w = CrcWriter::new(w);
        w.write_all(SNAPSHOT_MAGIC)?;
        codec::put_u64(&mut w, seq)?;
        codec::put_u32(&mut w, self.config.dim as u32)?;
        codec::put_u32(&mut w, self.ids.len() as u32)?;
        codec::put_f32s(&mut w, self.vectors.raw())?;
        for id in &self.ids {
            codec::put_u64(&mut w, *id)?;
        }
        codec::put_u32(&mut w, self.deleted.words().len() as u32)?;
        for word in self.deleted.words() {
            codec::put_u64(&mut w, *word)?;
        }
        for p in &self.payloads {
            match p {
                Some(p) => codec::put_bytes(&mut w, &serde_json::to_vec(p)?)?,
                None => codec::put_u32(&mut w, 0)?,
            }
        }
        self.index.write_to(&mut w)?;
        w.finish()?.flush()
    }

    /// Reads a snapshot written by [`Collection::write_snapshot`]; returns it with its sequence number.
    pub fn read_snapshot(r: impl Read, config: CollectionConfig) -> io::Result<(Self, u64)> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        let mut r = CrcReader::new(r);
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic)?;
        if &magic != SNAPSHOT_MAGIC {
            return Err(bad("not a Lodestone snapshot"));
        }
        let seq = codec::get_u64(&mut r)?;
        let dim = codec::get_u32(&mut r)? as usize;
        if dim != config.dim {
            return Err(bad("snapshot dimension differs from the collection's"));
        }
        let n = codec::get_u32(&mut r)? as usize;
        let mut data = Vec::new();
        codec::get_f32s(&mut r, n * dim, &mut data)?;
        let mut ids = Vec::with_capacity(n);
        for _ in 0..n {
            ids.push(codec::get_u64(&mut r)?);
        }
        let words = codec::get_u32(&mut r)? as usize;
        if words > n / 64 + 1 {
            return Err(bad("deleted set larger than the collection"));
        }
        let mut deleted = Vec::with_capacity(words);
        for _ in 0..words {
            deleted.push(codec::get_u64(&mut r)?);
        }
        let deleted = BitSet::from_words(deleted);
        let mut payloads = Vec::with_capacity(n);
        for _ in 0..n {
            let bytes = codec::get_bytes(&mut r, MAX_PAYLOAD_BYTES)?;
            payloads.push(if bytes.is_empty() { None } else { Some(serde_json::from_slice(&bytes)?) });
        }
        let index = Hnsw::read_from(&mut r, config.hnsw, config.metric)?;
        if index.len() != n {
            return Err(bad("graph size differs from the number of points"));
        }
        if !r.verify()? {
            return Err(bad("checksum mismatch"));
        }

        let mut offsets = HashMap::with_capacity(n);
        let mut text = config.text_field.as_ref().map(|_| TextIndex::new());
        for (o, id) in ids.iter().enumerate() {
            if deleted.contains(o as u32) {
                continue;
            }
            if offsets.insert(*id, o as u32).is_some() {
                return Err(bad("the same id is live twice"));
            }
            if let (Some(t), Some(field)) = (&mut text, &config.text_field) {
                if let Some(Value::String(s)) = payloads[o].as_ref().and_then(|p: &Payload| p.get(field)) {
                    t.add(o as u32, s);
                }
            }
        }
        let vectors = Vectors::from_raw(dim, data);
        Ok((Self { config, vectors, ids, offsets, payloads, deleted, index, text }, seq))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn config(dim: usize, metric: Metric) -> CollectionConfig {
        CollectionConfig {
            dim,
            metric,
            hnsw: HnswParams { m: 12, ef_construction: 80 },
            text_field: Some("text".into()),
        }
    }

    fn point(id: u64, vector: Vec<f32>, payload: Value) -> Point {
        Point { id, vector, payload: payload.as_object().cloned() }
    }

    /// 1000 points on a 2-D circle, payload with the angle's quadrant and a text label.
    fn circle(n: u64) -> Collection {
        let mut c = Collection::new(config(2, Metric::Cosine));
        let points: Vec<Point> = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let quadrant = (i * 4 / n) as i64;
                point(
                    i,
                    vec![a.cos(), a.sin()],
                    json!({"quadrant": quadrant, "text": format!("point number {i}")}),
                )
            })
            .collect();
        c.check(&points).unwrap();
        c.apply_upsert(&points);
        c
    }

    fn req(vector: Vec<f32>, k: usize) -> SearchRequest {
        SearchRequest { vector, k, ..Default::default() }
    }

    #[test]
    fn finds_neighbours_on_the_circle() {
        let c = circle(1000);
        let hits = c.search(&req(vec![1.0, 0.0], 3)).unwrap();
        let ids: Vec<u64> = hits.iter().map(|h| h.id).collect();
        assert_eq!(ids[0], 0);
        assert!(ids.contains(&1) && ids.contains(&999));
        assert!((hits[0].score - 1.0).abs() < 1e-5);
    }

    #[test]
    fn index_and_exact_agree() {
        let c = circle(1000);
        for angle in [0.3f32, 1.9, 4.4] {
            let mut r = req(vec![angle.cos(), angle.sin()], 10);
            let approx: Vec<u64> = c.search(&r).unwrap().iter().map(|h| h.id).collect();
            r.exact = true;
            let exact: Vec<u64> = c.search(&r).unwrap().iter().map(|h| h.id).collect();
            assert_eq!(approx, exact);
        }
    }

    #[test]
    fn upsert_replaces_and_delete_removes() {
        let mut c = circle(100);
        assert!(c.info().memory_bytes > 100 * (2 * 4 + 8));
        // Between points 49 and 50, closer to the query than either.
        let moved = point(0, vec![-1.0, 0.02], json!({"text": "moved"}));
        c.apply_upsert(&[moved]);
        assert_eq!(c.len(), 100);
        assert_eq!(c.info().deleted, 1);
        let top = &c.search(&req(vec![-1.0, 0.02], 1)).unwrap()[0];
        assert_eq!(top.id, 0);
        assert_eq!(c.apply_delete(&[0, 0, 12345]), 1);
        assert!(c.get(0).is_none());
        assert!(c.search(&req(vec![-1.0, 0.0], 100)).unwrap().iter().all(|h| h.id != 0));
        assert_eq!(c.search(&req(vec![-1.0, 0.0], 1000)).unwrap().len(), 99);
    }

    #[test]
    fn filtered_search_uses_index_or_exact_scan() {
        let c = circle(2000);
        // Broad filter (a quarter of points): graph search.
        let f: Filter = serde_json::from_value(json!({"must": [{"key": "quadrant", "match": 2}]})).unwrap();
        let mut r = req(vec![1.0, 0.0], 5);
        r.filter = Some(f);
        r.with_payload = true;
        let hits = c.search(&r).unwrap();
        assert_eq!(hits.len(), 5);
        assert!(hits.iter().all(|h| h.payload.as_ref().unwrap()["quadrant"] == 2));
        // The quadrant-2 points closest to angle 0 are those nearest angle pi/2 (ids just above 1000)
        // or 3pi/2: whichever the index returns must equal the exact answer.
        let approx: Vec<u64> = hits.iter().map(|h| h.id).collect();
        r.exact = true;
        let exact: Vec<u64> = c.search(&r).unwrap().iter().map(|h| h.id).collect();
        assert_eq!(approx, exact);
        // Very selective filter: exact scan over matches.
        let f: Filter = serde_json::from_value(json!({"must": [{"has_id": [7, 1500]}]})).unwrap();
        let mut r = req(vec![1.0, 0.0], 5);
        r.filter = Some(f);
        let ids: Vec<u64> = c.search(&r).unwrap().iter().map(|h| h.id).collect();
        assert_eq!(ids, [7, 1500]);
    }

    #[test]
    fn rejects_bad_input() {
        let c = circle(10);
        assert!(matches!(c.check(&[point(1, vec![1.0], json!({}))]), Err(Error::Dimension { .. })));
        assert!(matches!(
            c.check(&[point(1, vec![f32::NAN, 1.0], json!({}))]),
            Err(Error::NonFinite { id: 1 })
        ));
        assert!(matches!(c.check(&[point(2, vec![0.0, 0.0], json!({}))]), Err(Error::ZeroVector { id: 2 })));
        assert!(c.search(&req(vec![0.0, 0.0], 1)).is_err());
        assert!(c.search(&req(vec![1.0, 0.0], 0)).is_err());
        assert!(c.search(&req(vec![1.0, 0.0], MAX_K + 1)).is_err());
        let big = json!({"blob": "x".repeat(MAX_PAYLOAD_BYTES)});
        assert!(c.check(&[point(3, vec![1.0, 0.0], big)]).is_err());
    }

    #[test]
    fn text_and_hybrid_search() {
        let mut c = Collection::new(config(2, Metric::L2));
        let docs = [
            (1, [0.0, 0.0], "rust storage engine"),
            (2, [10.0, 0.0], "rust web framework"),
            (3, [0.1, 0.0], "gardening tips"),
        ];
        let points: Vec<Point> =
            docs.iter().map(|(id, v, t)| point(*id, v.to_vec(), json!({ "text": t }))).collect();
        c.apply_upsert(&points);
        let t =
            c.text_search(&TextSearchRequest { query: "rust".into(), k: 5, ..Default::default() }).unwrap();
        assert_eq!(t.len(), 2);
        assert!(t[0].score > 0.0);
        let h = c
            .hybrid_search(&HybridSearchRequest {
                vector: vec![0.0, 0.0],
                query: "rust".into(),
                k: 3,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(h[0].id, 1, "first in both lists");
        c.apply_delete(&[1]);
        let t =
            c.text_search(&TextSearchRequest { query: "rust".into(), k: 5, ..Default::default() }).unwrap();
        assert_eq!(t.iter().map(|h| h.id).collect::<Vec<_>>(), [2]);
        let mut plain = config(2, Metric::L2);
        plain.text_field = None;
        let plain = Collection::new(plain);
        let r = TextSearchRequest { query: "x".into(), k: 1, ..Default::default() };
        assert!(matches!(plain.text_search(&r), Err(Error::NoTextIndex)));
    }

    #[test]
    fn snapshot_round_trip() {
        let mut c = circle(500);
        c.apply_delete(&[3, 4]);
        c.apply_upsert(&[point(10, vec![0.0, 1.0], json!({"text": "updated"}))]);
        let mut buf = Vec::new();
        c.write_snapshot(&mut buf, 77).unwrap();
        let (back, seq) = Collection::read_snapshot(buf.as_slice(), c.config.clone()).unwrap();
        assert_eq!(seq, 77);
        // Allocations are exact after loading, so only the memory estimate may differ.
        let without_memory = |i: CollectionInfo| CollectionInfo { memory_bytes: 0, ..i };
        assert_eq!(without_memory(back.info()), without_memory(c.info()));
        assert_eq!(back.get(10), c.get(10));
        let r = req(vec![0.2, 0.9], 10);
        assert_eq!(back.search(&r).unwrap(), c.search(&r).unwrap());
        let t = TextSearchRequest { query: "updated".into(), k: 3, ..Default::default() };
        assert_eq!(back.text_search(&t).unwrap()[0].id, 10);

        let mid = buf.len() / 2;
        buf[mid] ^= 1;
        assert!(Collection::read_snapshot(buf.as_slice(), c.config.clone()).is_err());
    }

    #[test]
    fn live_points_rebuild_an_equivalent_collection() {
        let mut c = circle(300);
        c.apply_delete(&[1, 2, 3]);
        let mut fresh = Collection::new(c.config.clone());
        fresh.apply_upsert(&c.live_points());
        assert_eq!(fresh.len(), 297);
        assert_eq!(fresh.info().deleted, 0);
        let r = SearchRequest { exact: true, ..req(vec![1.0, 0.1], 10) };
        let ids = |c: &Collection| c.search(&r).unwrap().iter().map(|h| h.id).collect::<Vec<_>>();
        assert_eq!(ids(&fresh), ids(&c));
    }
}
