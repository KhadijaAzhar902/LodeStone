//! Benchmark datasets: synthetic clusters, or the TEXMEX `.fvecs` / `.ivecs` files (SIFT, GIST).

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

pub struct Dataset {
    pub dim: usize,
    pub base: Vec<Vec<f32>>,
    pub queries: Vec<Vec<f32>>,
    /// Ids of the true nearest neighbours of each query, if the dataset ships them.
    pub truth: Option<Vec<Vec<u32>>>,
}

/// xorshift64* with Box-Muller for normal samples: deterministic and dependency-free.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    pub fn normal(&mut self) -> f32 {
        let (u, v) = (self.uniform(), self.uniform());
        ((-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()) as f32
    }
}

/// A mixture of Gaussian clusters, closer to real embeddings than uniform noise. Queries are
/// drawn from the same mixture.
pub fn synthetic(n: usize, queries: usize, dim: usize, seed: u64) -> Dataset {
    let mut rng = Rng::new(seed);
    let clusters = (n / 1000).clamp(10, 1000);
    let centers: Vec<Vec<f32>> = (0..clusters).map(|_| (0..dim).map(|_| rng.normal()).collect()).collect();
    let sample = |rng: &mut Rng| -> Vec<f32> {
        let c = &centers[(rng.next_u64() % clusters as u64) as usize];
        c.iter().map(|x| x + 0.35 * rng.normal()).collect()
    };
    let base = (0..n).map(|_| sample(&mut rng)).collect();
    let queries = (0..queries).map(|_| sample(&mut rng)).collect();
    Dataset { dim, base, queries, truth: None }
}

fn read_vecs<T>(path: &Path, limit: usize, decode: impl Fn([u8; 4]) -> T) -> std::io::Result<Vec<Vec<T>>> {
    let mut r = BufReader::new(File::open(path)?);
    let mut out = Vec::new();
    let mut head = [0u8; 4];
    while out.len() < limit {
        match r.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let dim = u32::from_le_bytes(head) as usize;
        let mut buf = vec![0u8; dim * 4];
        r.read_exact(&mut buf)?;
        out.push(buf.chunks_exact(4).map(|c| decode([c[0], c[1], c[2], c[3]])).collect());
    }
    Ok(out)
}

/// Loads `<prefix>_base.fvecs`, `<prefix>_query.fvecs` and, if present, `<prefix>_groundtruth.ivecs`.
pub fn texmex(prefix: &str, limit: usize, queries: usize) -> std::io::Result<Dataset> {
    let base = read_vecs(Path::new(&format!("{prefix}_base.fvecs")), limit, f32::from_le_bytes)?;
    let q = read_vecs(Path::new(&format!("{prefix}_query.fvecs")), queries, f32::from_le_bytes)?;
    let gt_path = format!("{prefix}_groundtruth.ivecs");
    // The shipped ground truth refers to the full base set; only use it when all of it is loaded.
    let full = read_vecs(Path::new(&format!("{prefix}_base.fvecs")), usize::MAX, |_| 0u8).map(|v| v.len());
    let truth = match (Path::new(&gt_path).exists(), full) {
        (true, Ok(total)) if total == base.len() => {
            Some(read_vecs(Path::new(&gt_path), queries, u32::from_le_bytes)?)
        }
        _ => None,
    };
    let dim = base.first().map_or(0, Vec::len);
    Ok(Dataset { dim, base, queries: q, truth })
}
