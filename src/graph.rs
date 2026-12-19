use std::collections::HashMap;
use std::sync::OnceLock;

use crate::links;
use crate::vault::Vault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Local,
    All,
}

#[derive(Debug)]
pub struct Graph {
    adjacent: Vec<Vec<usize>>,
    all: OnceLock<Map>,
    local: Vec<OnceLock<Map>>,
}

#[derive(Debug, PartialEq)]
pub struct Map {
    pub nodes: Vec<Node>,
    // Endpoints index nodes, not the vault.
    pub edges: Vec<(usize, usize)>,
}

#[derive(Debug, PartialEq)]
pub struct Node {
    pub id: usize,
    pub degree: usize,
    pub x: f32,
    pub y: f32,
}

impl Graph {
    pub fn build(vault: &Vault) -> Self {
        let notes = vault.notes();
        let ids: HashMap<_, _> = notes
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_str(), i))
            .collect();
        let mut adjacent = vec![Vec::new(); notes.len()];
        for (i, path) in notes.iter().enumerate() {
            let Ok(text) = vault.read(path) else { continue };
            for link in links::scan(links::body(&text)) {
                if let Some(target) = links::resolve(vault, path, &link.target) {
                    let j = ids[target.as_str()];
                    if i != j {
                        adjacent[i].push(j);
                        adjacent[j].push(i);
                    }
                }
            }
        }
        for neighbors in &mut adjacent {
            neighbors.sort_unstable();
            neighbors.dedup();
        }
        Self {
            adjacent,
            all: OnceLock::new(),
            local: (0..notes.len()).map(|_| OnceLock::new()).collect(),
        }
    }

    pub fn neighbors(&self, id: usize) -> &[usize] {
        &self.adjacent[id]
    }

    pub fn map(&self, center: Option<usize>) -> &Map {
        match center {
            Some(id) => self.local[id].get_or_init(|| self.layout(Some(id))),
            None => self.all.get_or_init(|| self.layout(None)),
        }
    }

    fn layout(&self, center: Option<usize>) -> Map {
        let mut edges = Vec::new();
        let node = |id| Node {
            id,
            degree: self.neighbors(id).len(),
            x: 0.,
            y: 0.,
        };
        let mut nodes: Vec<_> = if let Some(id) = center {
            let neighbors = self.neighbors(id);
            for (i, &a) in neighbors.iter().enumerate() {
                edges.push((0, i + 1));
                for &b in self.neighbors(a) {
                    if b > a
                        && let Ok(j) = neighbors.binary_search(&b)
                    {
                        edges.push((i + 1, j + 1));
                    }
                }
            }
            std::iter::once(id)
                .chain(neighbors.iter().copied())
                .map(node)
                .collect()
        } else {
            for (i, neighbors) in self.adjacent.iter().enumerate() {
                edges.extend(neighbors.iter().filter(|&&j| j > i).map(|&j| (i, j)));
            }
            (0..self.adjacent.len()).map(node).collect()
        };
        place(&mut nodes, &edges, center.is_some());
        Map { nodes, edges }
    }
}

// A sunflower seed spreads disconnected notes evenly. Give small local
// neighborhoods a ring to keep their labels clear of the center.
fn place(nodes: &mut [Node], edges: &[(usize, usize)], local: bool) {
    let n = nodes.len();
    let ring = local && n <= 12;
    for (i, node) in nodes.iter_mut().enumerate() {
        let (angle, radius) = if ring && i > 0 {
            (std::f32::consts::TAU * (i - 1) as f32 / (n - 1) as f32, 2.)
        } else {
            (2.3999631 * i as f32, (i as f32).sqrt())
        };
        node.x = angle.cos() * radius;
        node.y = angle.sin() * radius;
    }
    if !edges.is_empty() {
        relax(nodes, edges, local);
    }
    let (mut left, mut right, mut top, mut bottom) = (0f32, 0f32, 0f32, 0f32);
    for p in nodes.iter() {
        left = left.min(p.x);
        right = right.max(p.x);
        top = top.min(p.y);
        bottom = bottom.max(p.y);
    }
    let width = right - left;
    let height = bottom - top;
    let scale_x = width.max(height * 0.6).max(1.);
    let scale_y = height.max(width * 0.6).max(1.);
    for p in nodes {
        p.x = 0.5 + (p.x - (left + right) / 2.) / scale_x;
        p.y = 0.5 + (p.y - (top + bottom) / 2.) / scale_y;
    }
}

fn relax(nodes: &mut [Node], edges: &[(usize, usize)], local: bool) {
    const RANGE: f32 = 3.;
    let spring = 0.18 / (nodes.len() as f32 / 80.).sqrt().max(1.);
    let mut order: Vec<_> = (0..nodes.len()).collect();
    let mut force = vec![(0., 0.); nodes.len()];
    for step in 0..64 {
        force.fill((0., 0.));
        let mut pair = |i: usize, j: usize, x: f32, y: f32, strength: f32| {
            force[i].0 += x * strength;
            force[i].1 += y * strength;
            force[j].0 -= x * strength;
            force[j].1 -= y * strength;
        };
        // Sweep along x: only nearby pairs repel each other.
        order.sort_unstable_by(|&a, &b| nodes[a].x.total_cmp(&nodes[b].x));
        for (at, &i) in order.iter().enumerate() {
            let a = &nodes[i];
            for &j in &order[at + 1..] {
                let x = nodes[j].x - a.x;
                if x >= RANGE {
                    break;
                }
                let y = nodes[j].y - a.y;
                let d2 = x * x + y * y;
                if d2 < RANGE * RANGE {
                    pair(
                        i,
                        j,
                        x,
                        y,
                        0.25 * (1. / (RANGE * RANGE) - 1. / d2.max(0.001)),
                    );
                }
            }
        }
        for &(i, j) in edges {
            let x = nodes[j].x - nodes[i].x;
            let y = nodes[j].y - nodes[i].y;
            let length = (x * x + y * y).sqrt().max(0.01);
            pair(i, j, x, y, spring * (1. - 1.4 / length));
        }
        let limit = (64 - step) as f32 / 48.;
        for (i, p) in nodes.iter_mut().enumerate().skip(usize::from(local)) {
            let x = force[i].0 - 0.003 * p.x;
            let y = force[i].1 - 0.003 * p.y;
            let scale = limit / (x * x + y * y).sqrt().max(limit);
            p.x += scale * x;
            p.y += scale * y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighborhoods_include_backlinks_but_not_second_hops() {
        let root = std::env::temp_dir().join(format!("rbook-graph-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for (name, text) in [
            ("a.md", "[[a]] [[b]] [[b#other]] [also b](b.md) [[missing]]"),
            ("b.md", "[[a]] [[c]] [[d]]"),
            ("c.md", "[back](a.md)"),
            ("d.md", ""),
            ("orphan.md", "---\nlink: [[a]]\n---\n`[[b]]`"),
        ] {
            std::fs::write(root.join(name), text).unwrap();
        }
        let graph = Graph::build(&Vault::open(&root).unwrap());
        std::fs::remove_dir_all(root).unwrap();
        let all = graph.map(None);
        assert_eq!(all.edges, [(0, 1), (0, 2), (1, 2), (1, 3)]);
        assert_eq!(
            all.nodes.iter().map(|n| n.degree).collect::<Vec<_>>(),
            [2, 3, 2, 1, 0]
        );
        let local = graph.map(Some(0));
        assert_eq!(
            local.nodes.iter().map(|n| n.id).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(local.edges, [(0, 1), (1, 2), (0, 2)]);
        let orphan = &graph.map(Some(4)).nodes[0];
        assert_eq!((orphan.x, orphan.y), (0.5, 0.5));
    }

    #[test]
    fn repeated_layout_keeps_nodes_in_the_same_place() {
        let make = || {
            let mut nodes: Vec<_> = (0..80)
                .map(|id| Node {
                    id,
                    degree: 2,
                    x: 0.,
                    y: 0.,
                })
                .collect();
            let edges: Vec<_> = (1..80).map(|i| (i - 1, i)).collect();
            place(&mut nodes, &edges, false);
            nodes
        };
        let nodes = make();
        assert_eq!(nodes, make());
        for (i, p) in nodes.iter().enumerate() {
            assert!((0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y));
            assert!(!nodes[..i].iter().any(|q| (p.x, p.y) == (q.x, q.y)));
        }
    }
}
