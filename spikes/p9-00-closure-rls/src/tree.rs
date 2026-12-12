//! The generated org trees (spec §2.2) and the oracle: every node's subtree, computed from the
//! parent pointers outside the database.

use std::collections::{HashMap, HashSet};

use rand::Rng;
use rand_chacha::ChaCha8Rng;
use uuid::Uuid;

/// A tenant's tree: node 0 is the root, whose id is the tenant's id (C2).
#[derive(Clone, Debug)]
pub struct Tree {
    pub ids: Vec<Uuid>,
    pub parent: Vec<Option<usize>>,
    pub depth: Vec<u16>,
    pub children: Vec<Vec<usize>>,
}

pub fn uuid_from(rng: &mut ChaCha8Rng) -> Uuid {
    let bytes: [u8; 16] = rng.random();
    uuid::Builder::from_random_bytes(bytes).into_uuid()
}

impl Tree {
    fn with_root(root: Uuid) -> Self {
        Self {
            ids: vec![root],
            parent: vec![None],
            depth: vec![0],
            children: vec![vec![]],
        }
    }

    fn add(&mut self, parent: usize, id: Uuid) -> usize {
        let i = self.ids.len();
        self.ids.push(id);
        self.parent.push(Some(parent));
        self.depth.push(self.depth[parent] + 1);
        self.children.push(vec![]);
        self.children[parent].push(i);
        i
    }

    /// A tree from `(id, parent)` rows; `root` is the node without a parent.
    pub fn from_parents(root: Uuid, rows: &[(Uuid, Option<Uuid>)]) -> Self {
        let mut kids: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        for (id, p) in rows {
            if let Some(p) = p {
                kids.entry(*p).or_default().push(*id);
            }
        }
        let mut t = Tree::with_root(root);
        let mut i = 0;
        while i < t.len() {
            let id = t.ids[i];
            if let Some(cs) = kids.get(&id) {
                let mut cs = cs.clone();
                cs.sort();
                for c in cs {
                    t.add(i, c);
                }
            }
            i += 1;
        }
        assert_eq!(t.len(), rows.len(), "every node reachable from the root");
        t
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn index(&self) -> HashMap<Uuid, usize> {
        self.ids
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, i))
            .collect()
    }

    /// `n` and every node below it, by walking the children.
    pub fn subtree(&self, n: usize) -> Vec<usize> {
        let mut out = vec![n];
        let mut i = 0;
        while i < out.len() {
            out.extend(self.children[out[i]].iter().copied());
            i += 1;
        }
        out
    }

    pub fn subtree_set(&self, n: usize) -> HashSet<usize> {
        self.subtree(n).into_iter().collect()
    }

    pub fn is_ancestor_or_self(&self, a: usize, mut d: usize) -> bool {
        loop {
            if a == d {
                return true;
            }
            match self.parent[d] {
                Some(p) => d = p,
                None => return false,
            }
        }
    }

    /// Every `(ancestor, descendant, depth)` of the tree, from the parent pointers.
    pub fn closure(&self) -> Vec<(usize, usize, u16)> {
        let mut out = Vec::new();
        for d in 0..self.len() {
            let mut a = d;
            let mut k = 0u16;
            loop {
                out.push((a, d, k));
                match self.parent[a] {
                    Some(p) => {
                        a = p;
                        k += 1;
                    }
                    None => break,
                }
            }
        }
        out
    }

    pub fn max_depth(&self) -> u16 {
        self.depth.iter().copied().max().unwrap_or(0)
    }

    pub fn leaves(&self) -> Vec<usize> {
        (0..self.len())
            .filter(|&i| self.children[i].is_empty())
            .collect()
    }

    /// Recomputes `depth` after a parent pointer changed.
    pub fn move_subtree(&mut self, s: usize, q: usize) {
        let p = self.parent[s].expect("the root never moves");
        self.children[p].retain(|&c| c != s);
        self.children[q].push(s);
        self.parent[s] = Some(q);
        let base = self.depth[q] + 1;
        let shift = base as i32 - self.depth[s] as i32;
        for n in self.subtree(s) {
            self.depth[n] = (self.depth[n] as i32 + shift) as u16;
        }
    }
}

/// T-bal: branching 3 to depth 8 (9,841 nodes), topped up to `total` with leaves at depth 8.
pub fn balanced(root: Uuid, total: usize, rng: &mut ChaCha8Rng) -> Tree {
    let mut t = Tree::with_root(root);
    let mut level = vec![0usize];
    for _ in 1..=8 {
        let mut next = Vec::new();
        for &p in &level {
            for _ in 0..3 {
                let id = uuid_from(rng);
                next.push(t.add(p, id));
            }
        }
        level = next;
    }
    // Depth-7 nodes, in order, each get a fourth child until the total is reached.
    let depth7: Vec<usize> = (0..t.len()).filter(|&i| t.depth[i] == 7).collect();
    // Spread evenly over the depth-7 nodes, so every depth-2 subtree stays about 1,100 nodes.
    let extra = total.saturating_sub(t.len());
    for k in 0..extra {
        let id = uuid_from(rng);
        t.add(depth7[k * depth7.len() / extra], id);
    }
    t
}

/// T-skew: `total` nodes, max depth 8. One depth-1 node holds 60 % of the nodes; one chain of
/// single children reaches depth 8; about 30 % of inner nodes have one child.
pub fn skewed(root: Uuid, total: usize, rng: &mut ChaCha8Rng) -> Tree {
    let mut t = Tree::with_root(root);
    // The chain: root → c1 → … → c8, each with one child.
    let mut c = 0;
    for _ in 0..8 {
        let id = uuid_from(rng);
        c = t.add(c, id);
    }
    let _ = c;
    // Depth-1 nodes besides the chain's head: the heavy one and four light ones.
    let heavy = t.add(0, uuid_from(rng));
    let light: Vec<usize> = (0..4).map(|_| t.add(0, uuid_from(rng))).collect();
    let heavy_target = total * 6 / 10;
    let mut heavy_pool = vec![heavy];
    let mut light_pool: Vec<usize> = light.clone();
    let mut heavy_count = 1;
    while t.len() < total {
        let to_heavy = heavy_count < heavy_target;
        let pool = if to_heavy {
            &mut heavy_pool
        } else {
            &mut light_pool
        };
        // Mostly attach to a recent node (deep, narrow chains: single-child inner nodes);
        // otherwise anywhere in the region (bushy parts).
        let parent = loop {
            let cand = if rng.random_bool(0.35) {
                pool[pool.len() - 1 - rng.random_range(0..pool.len().min(3))]
            } else {
                pool[rng.random_range(0..pool.len())]
            };
            if t.depth[cand] < 8 {
                break cand;
            }
        };
        let id = uuid_from(rng);
        let n = t.add(parent, id);
        pool.push(n);
        if to_heavy {
            heavy_count += 1;
        }
    }
    t
}

/// T-noise: `total` nodes, depth 4, random attachment.
pub fn noise(root: Uuid, total: usize, rng: &mut ChaCha8Rng) -> Tree {
    let mut t = Tree::with_root(root);
    while t.len() < total {
        let p = loop {
            let cand = rng.random_range(0..t.len());
            if t.depth[cand] < 4 {
                break cand;
            }
        };
        let id = uuid_from(rng);
        t.add(p, id);
    }
    t
}

/// How the records spread over the nodes: the node index of each record.
pub fn spread_balanced(t: &Tree, records: usize, rng: &mut ChaCha8Rng) -> Vec<usize> {
    let leaves = t.leaves();
    let inner: Vec<usize> = (0..t.len())
        .filter(|&i| !t.children[i].is_empty())
        .collect();
    let on_leaves = records * 95 / 100;
    let mut out = Vec::with_capacity(records);
    for i in 0..on_leaves {
        out.push(leaves[i % leaves.len()]);
    }
    for i in 0..records - on_leaves {
        out.push(inner[i % inner.len()]);
    }
    // Shuffle so insertion order is not node order.
    use rand::seq::SliceRandom;
    out.shuffle(rng);
    out
}

/// Zipf (s = 1.1) over a random 80 % of the nodes; 20 % of the nodes hold nothing.
pub fn spread_zipf(t: &Tree, records: usize, s: f64, rng: &mut ChaCha8Rng) -> Vec<usize> {
    use rand::seq::SliceRandom;
    let mut nodes: Vec<usize> = (0..t.len()).collect();
    nodes.shuffle(rng);
    let holders = &nodes[..t.len() * 8 / 10];
    let weights: Vec<f64> = (1..=holders.len()).map(|k| (k as f64).powf(-s)).collect();
    let total: f64 = weights.iter().sum();
    let mut cum = Vec::with_capacity(weights.len());
    let mut acc = 0.0;
    for w in &weights {
        acc += w / total;
        cum.push(acc);
    }
    (0..records)
        .map(|_| {
            let u: f64 = rng.random();
            let k = cum.partition_point(|&c| c < u).min(holders.len() - 1);
            holders[k]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;

    #[test]
    fn balanced_has_ten_thousand_nodes_at_depth_eight() {
        let mut rng = ChaCha8Rng::seed_from_u64(1);
        let t = balanced(Uuid::nil(), 10_000, &mut rng);
        assert_eq!(t.len(), 10_000);
        assert_eq!(t.max_depth(), 8);
    }

    #[test]
    fn skewed_shape() {
        let mut rng = ChaCha8Rng::seed_from_u64(1);
        let t = skewed(Uuid::nil(), 10_000, &mut rng);
        assert_eq!(t.len(), 10_000);
        assert_eq!(t.max_depth(), 8);
        let heavy = t.children[0]
            .iter()
            .map(|&c| t.subtree(c).len())
            .max()
            .unwrap();
        assert!(heavy >= 5_900, "{heavy}");
    }

    #[test]
    fn closure_counts() {
        let mut rng = ChaCha8Rng::seed_from_u64(1);
        let mut t = balanced(Uuid::nil(), 9_841, &mut rng);
        let rows = t.closure().len();
        let sum: usize = t.depth.iter().map(|&d| d as usize + 1).sum();
        assert_eq!(rows, sum);
        let s = t.children[t.children[0][0]][0];
        let q = t.children[0][1];
        t.move_subtree(s, q);
        assert_eq!(t.depth[s], 2);
        assert!(t.is_ancestor_or_self(q, s));
    }
}
