//! Dense f64 MiniBatchKMeans for MemOS's fixed sklearn defaults.
//! Based on scikit-learn 1.8.0 _kmeans.py (BSD-3-Clause).
use crate::memos_partition::ClusterBackend;

/// NumPy legacy RandomState's MT19937 stream and sampling conventions.
struct RandomState {
    state: [u32; 624],
    index: usize,
}
impl RandomState {
    fn new(seed: u32) -> Self {
        let mut state = [0; 624];
        state[0] = seed;
        for i in 1..624 {
            state[i] = 1812433253u32
                .wrapping_mul(state[i - 1] ^ (state[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        Self { state, index: 624 }
    }
    fn next(&mut self) -> u32 {
        if self.index == 624 {
            for i in 0..624 {
                let y = (self.state[i] & 0x80000000) | (self.state[(i + 1) % 624] & 0x7fffffff);
                self.state[i] = self.state[(i + 397) % 624]
                    ^ (y >> 1)
                    ^ if y & 1 != 0 { 0x9908b0df } else { 0 };
            }
            self.index = 0;
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c5680;
        y ^= (y << 15) & 0xefc60000;
        y ^= y >> 18;
        y
    }
    fn uniform(&mut self) -> f64 {
        let a = (self.next() >> 5) as u64;
        let b = (self.next() >> 6) as u64;
        ((a << 26) + b) as f64 / 9007199254740992.0
    }
    fn index(&mut self, upper: usize) -> usize {
        let max = upper - 1;
        if max == 0 {
            return 0;
        }
        let mut mask = max as u32;
        mask |= mask >> 1;
        mask |= mask >> 2;
        mask |= mask >> 4;
        mask |= mask >> 8;
        mask |= mask >> 16;
        loop {
            let value = self.next() & mask;
            if value as usize <= max {
                return value as usize;
            }
        }
    }
    fn permutation(&mut self, size: usize) -> Vec<usize> {
        let mut indices: Vec<_> = (0..size).collect();
        for i in (1..size).rev() {
            let j = self.index(i + 1);
            indices.swap(i, j);
        }
        indices
    }
}

pub struct MiniBatchKMeans;
pub struct ClusterFit {
    pub centers: Vec<Vec<f64>>,
    pub labels: Vec<usize>,
    pub steps: usize,
    pub inertia: f64,
}

fn squared(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}
fn assign(x: &[Vec<f64>], centers: &[Vec<f64>]) -> (Vec<usize>, f64) {
    let mut inertia = 0.0;
    let labels = x
        .iter()
        .map(|row| {
            let mut best = 0;
            let mut distance = squared(row, &centers[0]);
            for (i, center) in centers.iter().enumerate().skip(1) {
                let d = squared(row, center);
                if d < distance {
                    best = i;
                    distance = d;
                }
            }
            inertia += distance;
            best
        })
        .collect();
    (labels, inertia)
}
fn initialize(x: &[Vec<f64>], k: usize, rng: &mut RandomState) -> Vec<Vec<f64>> {
    // choice(..., p=uniform) consumes a double, unlike integer randint.
    let mut cumulative = 0.0;
    let target = rng.uniform();
    let mut first = x.len() - 1;
    for i in 0..x.len() {
        cumulative += 1.0 / x.len() as f64;
        if cumulative > target {
            first = i;
            break;
        }
    }
    let mut centers = vec![x[first].clone()];
    let mut closest: Vec<_> = x.iter().map(|row| squared(row, &centers[0])).collect();
    let trials = 2 + (k as f64).ln() as usize;
    for _ in 1..k {
        let potential: f64 = closest.iter().sum();
        let targets: Vec<_> = (0..trials).map(|_| rng.uniform() * potential).collect();
        let mut winner = 0;
        let mut best = f64::INFINITY;
        let mut winner_distances = Vec::new();
        for target in targets {
            let mut total = 0.0;
            let mut candidate = x.len() - 1;
            for (i, d) in closest.iter().enumerate() {
                total += d;
                if total >= target {
                    candidate = i;
                    break;
                }
            }
            let distances: Vec<_> = x
                .iter()
                .zip(&closest)
                .map(|(row, d)| squared(row, &x[candidate]).min(*d))
                .collect();
            let sum = distances.iter().sum();
            if sum < best {
                best = sum;
                winner = candidate;
                winner_distances = distances;
            }
        }
        centers.push(x[winner].clone());
        closest = winner_distances;
    }
    centers
}

impl MiniBatchKMeans {
    pub fn fit(&mut self, x: &[Vec<f64>], k: usize) -> Result<ClusterFit, String> {
        let n = x.len();
        let dim = x.first().map_or(0, Vec::len);
        if k == 0
            || k > n
            || n > u32::MAX as usize
            || dim == 0
            || x.iter()
                .any(|row| row.len() != dim || row.iter().any(|v| !v.is_finite()))
        {
            return Err("invalid dense clustering input".into());
        }
        let batch_size = n.min(256);
        let init_size = n.min((3 * batch_size).max(3 * k));
        let mut rng = RandomState::new(42);
        let validation: Vec<_> = (0..init_size).map(|_| x[rng.index(n)].clone()).collect();
        let initial: Vec<_> = if init_size < n {
            (0..init_size).map(|_| x[rng.index(n)].clone()).collect()
        } else {
            x.to_vec()
        };
        // n_init='auto' with k-means++ performs one initialization.
        let mut centers = initialize(&initial, k, &mut rng);
        let (_, initial_inertia) = assign(&validation, &centers);
        if !initial_inertia.is_finite() {
            return Err("clustering distance overflow".into());
        }
        let mut counts = vec![0.0; k];
        let mut since_reassign = 0;
        let mut ewa: Option<f64> = None;
        let mut minimum = f64::INFINITY;
        let mut no_improvement = 0;
        let n_steps = 100usize
            .checked_mul(n)
            .ok_or("clustering step count overflow")?
            / batch_size;
        let mut steps = 0;
        for step in 0..n_steps {
            let batch: Vec<_> = (0..batch_size).map(|_| x[rng.index(n)].clone()).collect();
            let (labels, inertia) = assign(&batch, &centers);
            if !inertia.is_finite() {
                return Err("clustering distance overflow".into());
            }
            since_reassign += batch_size;
            let reassign = counts.contains(&0.0) || since_reassign >= 10 * k;
            if reassign {
                since_reassign = 0;
            }
            for c in 0..k {
                let added = labels.iter().filter(|label| **label == c).count();
                if added == 0 {
                    continue;
                }
                for d in 0..dim {
                    let mut total = centers[c][d] * counts[c];
                    for (row, label) in batch.iter().zip(&labels) {
                        if *label == c {
                            total += row[d];
                        }
                    }
                    centers[c][d] = total / (counts[c] + added as f64);
                }
                counts[c] += added as f64;
            }
            if reassign {
                let maximum = counts.iter().copied().fold(0.0, f64::max);
                let mut reset: Vec<_> = (0..k).filter(|i| counts[*i] < 0.01 * maximum).collect();
                if reset.len() > batch_size / 2 {
                    reset.sort_by(|a, b| counts[*a].total_cmp(&counts[*b]).then(a.cmp(b)));
                    reset.truncate(batch_size / 2);
                    reset.sort_unstable();
                }
                if !reset.is_empty() {
                    let permutation = rng.permutation(batch_size);
                    let retained_min = (0..k)
                        .filter(|i| !reset.contains(i))
                        .map(|i| counts[i])
                        .fold(f64::INFINITY, f64::min);
                    for (c, index) in reset.into_iter().zip(permutation) {
                        centers[c] = batch[index].clone();
                        counts[c] = retained_min;
                    }
                }
            }
            steps = step + 1;
            if step == 0 {
                continue;
            }
            let mean = inertia / batch_size as f64;
            let alpha = (batch_size as f64 * 2.0 / (n as f64 + 1.0)).min(1.0);
            let value = ewa.map_or(mean, |previous| previous * (1.0 - alpha) + mean * alpha);
            ewa = Some(value);
            if value < minimum {
                minimum = value;
                no_improvement = 0;
            } else {
                no_improvement += 1;
            }
            if no_improvement >= 10 {
                break;
            }
        }
        let (labels, inertia) = assign(x, &centers);
        Ok(ClusterFit {
            centers,
            labels,
            steps,
            inertia,
        })
    }
}
impl ClusterBackend for MiniBatchKMeans {
    fn labels(&mut self, vectors: &[Vec<f64>], clusters: usize) -> Result<Vec<usize>, String> {
        self.fit(vectors, clusters).map(|fit| fit.labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numpy_randomstate_golden() {
        let mut r = RandomState::new(42);
        assert_eq!(
            (0..20).map(|_| r.index(25)).collect::<Vec<_>>(),
            vec![
                6, 19, 14, 10, 7, 20, 6, 18, 22, 10, 10, 23, 20, 3, 7, 23, 2, 21, 20, 1
            ]
        );
        let mut r = RandomState::new(42);
        assert_eq!(
            (0..5).map(|_| r.uniform()).collect::<Vec<_>>(),
            vec![
                0.3745401188473625,
                0.9507143064099162,
                0.7319939418114051,
                0.5986584841970366,
                0.15601864044243652
            ]
        );
        assert_eq!(
            RandomState::new(42).permutation(12),
            vec![10, 9, 0, 8, 5, 2, 1, 11, 4, 7, 3, 6]
        );
    }
    #[test]
    fn sklearn_180_differential_fixtures() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../third_party/memos/minibatch-fixtures.json"))
                .unwrap();
        for case in fixtures.as_array().unwrap() {
            let x: Vec<Vec<f64>> = serde_json::from_value(case["x"].clone()).unwrap();
            let fit = MiniBatchKMeans
                .fit(&x, case["k"].as_u64().unwrap() as usize)
                .unwrap();
            let labels: Vec<usize> = serde_json::from_value(case["labels"].clone()).unwrap();
            assert_eq!(fit.labels, labels, "{} labels", case["name"]);
            assert_eq!(
                fit.steps,
                case["steps"].as_u64().unwrap() as usize,
                "{} steps",
                case["name"]
            );
            let centers: Vec<Vec<f64>> = serde_json::from_value(case["centers"].clone()).unwrap();
            for (actual, expected) in fit.centers.iter().flatten().zip(centers.iter().flatten()) {
                assert!(
                    (actual - expected).abs() <= 1e-10 * (1.0 + expected.abs()),
                    "{} center {actual} != {expected}",
                    case["name"]
                );
            }
            let expected = case["inertia"].as_f64().unwrap();
            assert!(
                (fit.inertia - expected).abs() <= 1e-9 * (1.0 + expected.abs()),
                "{} inertia",
                case["name"]
            );
        }
    }
    #[test]
    fn separates_clusters_and_terminates_degenerate_input() {
        let x: Vec<_> = (0..60)
            .map(|i| vec![(i % 3) as f64 * 100.0, (i / 3) as f64 * 0.01])
            .collect();
        let fit = MiniBatchKMeans.fit(&x, 3).unwrap();
        for i in 3..60 {
            assert_eq!(fit.labels[i], fit.labels[i % 3]);
        }
        assert_ne!(fit.labels[0], fit.labels[1]);
        assert_ne!(fit.labels[1], fit.labels[2]);
        assert_ne!(fit.labels[0], fit.labels[2]);
        let fit = MiniBatchKMeans.fit(&vec![vec![1.0, 1.0]; 25], 2).unwrap();
        assert_eq!(fit.steps, 12);
        assert_eq!(fit.labels, vec![0; 25]);
        assert_eq!(fit.inertia, 0.0);
        assert!(MiniBatchKMeans.fit(&[vec![f64::NAN]], 1).is_err());
    }
}
