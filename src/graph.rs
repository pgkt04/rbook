use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;

use crate::links;
use crate::vault::Vault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Local,
    All,
}

const TINTS: usize = 8;

#[derive(Debug)]
pub struct Graph {
    adjacent: Vec<Vec<usize>>,
    folders: Vec<String>,
    tints: Vec<Option<usize>>,
    all: OnceLock<Map>,
    local: Vec<OnceLock<Map>>,
}

// One unit is about the length of a link between a note and its only neighbor.
#[derive(Debug, PartialEq)]
pub struct Map {
    pub nodes: Vec<Node>,
    // Endpoints index nodes, not the vault.
    pub edges: Vec<(usize, usize)>,
    width: f32,
    height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: usize,
    pub degree: usize,
    pub x: f32,
    pub y: f32,
}

impl Map {
    // Places every node in a width by height box, lying down or standing up as
    // the box does. A link gets at most `link` long, so a small graph stays compact.
    pub fn fit(&self, width: f32, height: f32, link: f32) -> Vec<(f32, f32)> {
        const STRETCH: f32 = 1.35;
        let turned = (self.width > self.height) != (width > height);
        let (across, down) = if turned {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let full = (width / across.max(0.01), height / down.max(0.01));
        let even = full.0.min(full.1).min(link);
        let (sx, sy) = (
            full.0.min(even * STRETCH).min(link),
            full.1.min(even * STRETCH).min(link),
        );
        self.nodes
            .iter()
            .map(|n| {
                let (x, y) = if turned { (n.y, n.x) } else { (n.x, n.y) };
                (width / 2. + x * sx, height / 2. + y * sy)
            })
            .collect()
    }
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
        let (folders, tints) = tint(notes);
        Self {
            adjacent,
            folders,
            tints,
            all: OnceLock::new(),
            local: (0..notes.len()).map(|_| OnceLock::new()).collect(),
        }
    }

    pub fn neighbors(&self, id: usize) -> &[usize] {
        &self.adjacent[id]
    }

    // The biggest top folders, most notes first. A note's tint indexes them.
    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    pub fn tint(&self, id: usize) -> Option<usize> {
        self.tints[id]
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
        let nodes: Vec<_> = if let Some(id) = center {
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
        arrange(nodes, edges)
    }
}

// What part of a fitted map shows. The middle of the view is a share of the map each
// way, so it holds when the window changes size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
}

impl Camera {
    pub const HOME: Camera = Camera {
        zoom: 1.,
        x: 0.5,
        y: 0.5,
    };
    pub const STEP: f32 = 1.5;
    pub const MAX: f32 = 8.;

    // Zooms with the point at `at`, a share of the view each way, staying where it is.
    #[must_use]
    pub fn zoom_to(self, zoom: f32, at: (f32, f32)) -> Camera {
        let zoom = zoom.clamp(1., Self::MAX);
        let slide = 1. / self.zoom - 1. / zoom;
        Camera {
            zoom,
            x: self.x + (at.0 - 0.5) * slide,
            y: self.y + (at.1 - 0.5) * slide,
        }
        .held()
    }

    // Moves by a share of the view each way.
    #[must_use]
    pub fn pan(self, by: (f32, f32)) -> Camera {
        Camera {
            x: self.x + by.0 / self.zoom,
            y: self.y + by.1 / self.zoom,
            ..self
        }
        .held()
    }

    #[must_use]
    pub fn look_at(self, x: f32, y: f32) -> Camera {
        Camera { x, y, ..self }.held()
    }

    // Where a spot of a map fitted to `size` shows in a view of that size.
    pub fn project(self, spot: (f32, f32), size: (f32, f32)) -> (f32, f32) {
        (
            ((spot.0 / size.0 - self.x) * self.zoom + 0.5) * size.0,
            ((spot.1 / size.1 - self.y) * self.zoom + 0.5) * size.1,
        )
    }

    // The view never leaves the map.
    fn held(self) -> Camera {
        let half = 0.5 / self.zoom;
        Camera {
            x: self.x.clamp(half, 1. - half),
            y: self.y.clamp(half, 1. - half),
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Below,
    Above,
    Right,
    Left,
}

#[derive(Debug)]
pub struct Label {
    pub node: usize,
    pub side: Side,
    // The top left corner.
    pub x: f32,
    pub y: f32,
}

// What a renderer needs its labels to keep clear of, in its own units.
pub struct Sheet<'a> {
    pub size: (f32, f32),
    pub spots: &'a [(f32, f32)],
    pub radii: &'a [f32],
    // Dots smaller than this may end up under a label.
    pub solid: f32,
    pub line: f32,
    pub gap: (f32, f32),
}

impl Sheet<'_> {
    // Names nodes in the given order while there is room, each on the side with the
    // fewest links when it can.
    pub fn label(
        &self,
        map: &Map,
        order: impl IntoIterator<Item = usize>,
        width: impl Fn(usize) -> f32,
    ) -> Vec<Label> {
        let mut pull = vec![(0., 0.); map.nodes.len()];
        let mut busy = vec![[0usize; 4]; map.nodes.len()];
        for &(a, b) in &map.edges {
            let (x, y) = (
                self.spots[b].0 - self.spots[a].0,
                self.spots[b].1 - self.spots[a].1,
            );
            pull[a] = (pull[a].0 + x, pull[a].1 + y);
            pull[b] = (pull[b].0 - x, pull[b].1 - y);
            busy[a][toward(x, y) as usize] += 1;
            busy[b][toward(-x, -y) as usize] += 1;
        }
        let mut taken: Vec<(f32, f32, f32)> = Vec::new();
        let mut labels = Vec::new();
        for node in order {
            let wide = width(node);
            let mut sides = sides(pull[node]);
            sides.sort_by_key(|side| busy[node][*side as usize]);
            let free = sides.into_iter().find_map(|side| {
                let (x, y) = self.corner(node, side, wide);
                let inside =
                    x >= 0. && y >= 0. && x + wide <= self.size.0 && y + self.line <= self.size.1;
                (inside && self.clear(&taken, node, (x, y, wide))).then_some((side, x, y))
            });
            if let Some((side, x, y)) = free {
                taken.push((x, y, wide));
                labels.push(Label { node, side, x, y });
            }
        }
        labels
    }

    pub fn corner(&self, node: usize, side: Side, wide: f32) -> (f32, f32) {
        let ((x, y), r) = (self.spots[node], self.radii[node]);
        match side {
            Side::Below => (x - wide / 2., y + r + self.gap.1),
            Side::Above => (x - wide / 2., y - r - self.gap.1 - self.line),
            Side::Right => (x + r + self.gap.0, y - self.line / 2.),
            Side::Left => (x - r - self.gap.0 - wide, y - self.line / 2.),
        }
    }

    fn clear(&self, taken: &[(f32, f32, f32)], node: usize, (x, y, wide): (f32, f32, f32)) -> bool {
        let apart = |&(a, b, w): &(f32, f32, f32)| {
            a >= x + wide + self.gap.0 || x >= a + w + self.gap.0 || (b - y).abs() >= self.line
        };
        taken.iter().all(apart)
            && self
                .spots
                .iter()
                .zip(self.radii)
                .enumerate()
                .all(|(i, (&(a, b), &r))| {
                    i == node
                        || r < self.solid
                        || a + r <= x
                        || a - r >= x + wide
                        || b + r <= y
                        || b - r >= y + self.line
                })
    }
}

// Labels are wide, so a slightly slanted link still runs through one beside its note.
fn toward(x: f32, y: f32) -> Side {
    match (x.abs() > 0.8 * y.abs(), x > 0., y > 0.) {
        (true, true, _) => Side::Right,
        (true, false, _) => Side::Left,
        (false, _, true) => Side::Below,
        (false, _, false) => Side::Above,
    }
}

fn sides((x, y): (f32, f32)) -> [Side; 4] {
    use Side::{Above, Below, Left, Right};
    let across = if x > 0. { [Left, Right] } else { [Right, Left] };
    let down = if y > 0. {
        [Above, Below]
    } else {
        [Below, Above]
    };
    if x.abs() > 1.5 * y.abs() {
        [across[0], down[0], down[1], across[1]]
    } else {
        [down[0], across[0], across[1], down[1]]
    }
}

fn tint(notes: &[String]) -> (Vec<String>, Vec<Option<usize>>) {
    let top = |path: &String| path.split_once('/').map(|(top, _)| top.to_owned());
    let mut sizes: HashMap<String, usize> = HashMap::new();
    for folder in notes.iter().filter_map(top) {
        *sizes.entry(folder).or_default() += 1;
    }
    let mut folders: Vec<_> = sizes.into_iter().collect();
    folders.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let folders: Vec<_> = folders.into_iter().take(TINTS).map(|(f, _)| f).collect();
    let tints = notes
        .iter()
        .map(|path| folders.iter().position(|f| Some(f) == top(path).as_ref()))
        .collect();
    (folders, tints)
}

const GOLDEN: f32 = 2.399_963_2;

fn arrange(mut nodes: Vec<Node>, edges: Vec<(usize, usize)>) -> Map {
    let mut near = vec![Vec::new(); nodes.len()];
    for &(a, b) in &edges {
        near[a].push(b);
        near[b].push(a);
    }
    let (linked, alone): (Vec<_>, Vec<_>) = (0..nodes.len()).partition(|&i| !near[i].is_empty());
    let spots = relax(&seed(&near, &linked), &near, &edges);
    let (mut left, mut right) = (f32::MAX, f32::MIN);
    let (mut top, mut bottom) = (f32::MAX, f32::MIN);
    for &i in &linked {
        (nodes[i].x, nodes[i].y) = spots[i];
        (left, right) = (left.min(spots[i].0), right.max(spots[i].0));
        (top, bottom) = (top.min(spots[i].1), bottom.max(spots[i].1));
    }
    let (mut width, mut height) = (0., 0.);
    if !linked.is_empty() {
        (width, height) = (right - left, bottom - top);
        for &i in &linked {
            nodes[i].x -= (left + right) / 2.;
            nodes[i].y -= (top + bottom) / 2.;
        }
    }
    let ring = linked
        .iter()
        .map(|&i| (nodes[i].x / width.max(1.)).hypot(nodes[i].y / height.max(1.)))
        .fold(0., f32::max);
    let halo = orbit(alone.len(), ring * width, ring * height);
    for (&i, spot) in alone.iter().zip(halo) {
        (nodes[i].x, nodes[i].y) = spot;
        width = width.max(2. * spot.0.abs());
        height = height.max(2. * spot.1.abs());
    }
    Map {
        nodes,
        edges,
        width,
        height,
    }
}

// Notes without links circle the rest on even rings, out of its way.
fn orbit(count: usize, rx: f32, ry: f32) -> Vec<(f32, f32)> {
    const APART: f32 = 0.55;
    let mut spots = Vec::with_capacity(count);
    if rx.max(ry) == 0. {
        spots.extend((0..count).map(|i| {
            let (angle, radius) = (GOLDEN * i as f32, APART * (i as f32).sqrt());
            (angle.cos() * radius, angle.sin() * radius)
        }));
        return spots;
    }
    let (mut rx, mut ry) = (rx + 1., ry + 1.);
    while spots.len() < count {
        let round = std::f32::consts::PI * (2. * (rx * rx + ry * ry)).sqrt();
        let here = ((round / APART) as usize).max(1).min(count - spots.len());
        // Even steps along an ellipse, not even angles, which would bunch up at its ends.
        let steps = 720;
        let point = |i: usize| {
            let angle = std::f32::consts::TAU * i as f32 / steps as f32;
            (angle.cos() * rx, angle.sin() * ry)
        };
        let step = |i: usize| {
            let (a, b) = (point(i), point(i + 1));
            (b.0 - a.0).hypot(b.1 - a.1)
        };
        let gap = (0..steps).map(step).sum::<f32>() / here as f32;
        let (mut walked, mut placed) = (0., 0);
        for i in 0..steps {
            while placed < here && walked >= gap * placed as f32 {
                spots.push(point(i));
                placed += 1;
            }
            walked += step(i);
        }
        rx += APART;
        ry += APART;
    }
    spots
}

// Each note starts beside the one it was reached from, hubs first, so the
// simulation untangles little and lands in the same place every time.
fn seed(near: &[Vec<usize>], linked: &[usize]) -> Vec<(f32, f32)> {
    let mut spots = vec![(0., 0.); near.len()];
    let mut seen = vec![false; near.len()];
    let mut hubs = linked.to_vec();
    hubs.sort_by_key(|&i| std::cmp::Reverse(near[i].len()));
    let mut placed = 0;
    for hub in hubs {
        if seen[hub] {
            continue;
        }
        seen[hub] = true;
        let away = (placed as f32).sqrt();
        let angle = GOLDEN * placed as f32;
        spots[hub] = (angle.cos() * away, angle.sin() * away);
        let mut queue = VecDeque::from([hub]);
        while let Some(i) = queue.pop_front() {
            placed += 1;
            for &j in &near[i] {
                if !seen[j] {
                    seen[j] = true;
                    let angle = GOLDEN * (placed + queue.len()) as f32;
                    spots[j] = (spots[i].0 + angle.cos(), spots[i].1 + angle.sin());
                    queue.push_back(j);
                }
            }
        }
    }
    spots
}

// Springs along links, repulsion between all notes (Barnes-Hut), and a pull to
// the middle that is weaker sideways, as most windows are wide.
fn relax(spots: &[(f32, f32)], near: &[Vec<usize>], edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    const STEPS: usize = 300;
    const COOL: f32 = 0.977_237;
    const DRAG: f32 = 0.6;
    const PUSH: f32 = 0.09;
    const PULL: (f32, f32) = (0.022, 0.05);
    let degree = |i: usize| near[i].len() as f32;
    let mut bodies: Vec<_> = spots
        .iter()
        .enumerate()
        .filter(|(i, _)| !near[*i].is_empty())
        .map(|(i, &(x, y))| Body {
            i,
            x,
            y,
            mass: 1. + 0.12 * degree(i),
        })
        .collect();
    let mut spots = spots.to_vec();
    let mut speed = vec![(0f32, 0f32); spots.len()];
    let mut cells = Vec::with_capacity(2 * bodies.len());
    let mut heat = 1.;
    for _ in 0..STEPS {
        heat *= COOL;
        for &(a, b) in edges {
            let few = degree(a).min(degree(b));
            let x = spots[b].0 + speed[b].0 - spots[a].0 - speed[a].0;
            let y = spots[b].1 + speed[b].1 - spots[a].1 - speed[a].1;
            let long = x.hypot(y).max(0.001);
            let pull = (long - (0.7 + 0.45 * few.sqrt())) / long * heat / few;
            let share = degree(a) / (degree(a) + degree(b));
            speed[b].0 -= x * pull * share;
            speed[b].1 -= y * pull * share;
            speed[a].0 += x * pull * (1. - share);
            speed[a].1 += y * pull * (1. - share);
        }
        for body in &mut bodies {
            (body.x, body.y) = spots[body.i];
        }
        cells.clear();
        divide(&mut cells, &mut bodies, 0);
        for body in &bodies {
            let (x, y) = push(&cells, body);
            let v = &mut speed[body.i];
            v.0 = (v.0 + (x * PUSH - body.x * PULL.0) * heat) * DRAG;
            v.1 = (v.1 + (y * PUSH - body.y * PULL.1) * heat) * DRAG;
            spots[body.i].0 += v.0;
            spots[body.i].1 += v.1;
        }
    }
    spots
}

#[derive(Clone, Copy)]
struct Body {
    i: usize,
    x: f32,
    y: f32,
    mass: f32,
}

// A quadtree in walking order: past a cell's children comes `next`.
struct Cell {
    x: f32,
    y: f32,
    mass: f32,
    size: f32,
    next: usize,
}

fn divide(cells: &mut Vec<Cell>, bodies: &mut [Body], depth: usize) {
    const DEEPEST: usize = 24;
    let (mut x, mut y, mut mass) = (0., 0., 0.);
    let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for b in bodies.iter() {
        x += b.x * b.mass;
        y += b.y * b.mass;
        mass += b.mass;
        low = (low.0.min(b.x), low.1.min(b.y));
        high = (high.0.max(b.x), high.1.max(b.y));
    }
    if bodies.is_empty() {
        return;
    }
    let at = cells.len();
    let size = (high.0 - low.0).max(high.1 - low.1);
    cells.push(Cell {
        x: x / mass,
        y: y / mass,
        mass,
        size,
        next: 0,
    });
    if bodies.len() > 1 && size > 0. && depth < DEEPEST {
        let (cx, cy) = ((low.0 + high.0) / 2., (low.1 + high.1) / 2.);
        let quarter = |b: &Body| usize::from(b.x > cx) + 2 * usize::from(b.y > cy);
        bodies.sort_unstable_by_key(quarter);
        let mut rest = bodies;
        for q in 0..4 {
            let cut = rest.partition_point(|b| quarter(b) <= q);
            let (here, after) = std::mem::take(&mut rest).split_at_mut(cut);
            divide(cells, here, depth + 1);
            rest = after;
        }
    }
    cells[at].next = cells.len();
}

fn push(cells: &[Cell], body: &Body) -> (f32, f32) {
    const NEAR: f32 = 0.8;
    // Beyond this notes ignore each other, or the crowd in the middle would press
    // every hub's own notes flat against its far side.
    const REACH: f32 = 5.;
    let (mut fx, mut fy) = (0., 0.);
    let mut at = 0;
    while let Some(cell) = cells.get(at) {
        let (x, y) = (body.x - cell.x, body.y - cell.y);
        let d2 = x * x + y * y;
        if cell.next > at + 1 && cell.size * cell.size > NEAR * d2 {
            at += 1;
            continue;
        }
        if d2 > 0. && d2 < REACH * REACH {
            let force = cell.mass / d2.max(0.02);
            fx += x * force;
            fy += y * force;
        }
        at = cell.next;
    }
    (fx, fy)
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
        assert_eq!(graph.map(Some(4)).fit(80., 40., 9.), [(40., 20.)]);
    }

    fn chain(len: usize, alone: usize) -> Map {
        let nodes = (0..len + alone)
            .map(|id| Node {
                id,
                degree: usize::from(id < len),
                x: 0.,
                y: 0.,
            })
            .collect();
        arrange(nodes, (1..len).map(|i| (i - 1, i)).collect())
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_and_stays_on_the_map() {
        let size = (200., 100.);
        let close = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1) < 0.01;
        let spot = (150., 30.);
        let first = Camera::HOME.zoom_to(3., (0.6, 0.4));
        let seen = first.project(spot, size);
        let at = (seen.0 / size.0, seen.1 / size.1);
        for zoom in [1.5, 4., Camera::MAX, 100.] {
            let next = first.zoom_to(zoom, at);
            assert!(next.zoom <= Camera::MAX);
            assert!(close(next.project(spot, size), seen), "{zoom}");
        }
        assert_eq!(first.pan((9., -9.)).zoom_to(0.1, (0., 1.)), Camera::HOME);
        let corner = first.pan((-9., -9.));
        assert!(close(corner.project((0., 0.), size), (0., 0.)));
        assert!(close(first.pan((9., 9.)).project(size, size), size));
    }

    #[test]
    fn repeated_layout_keeps_every_node_in_its_own_place_inside_the_box() {
        for (len, alone) in [(80, 0), (80, 300), (0, 50), (2, 1), (0, 1)] {
            let map = chain(len, alone);
            assert_eq!(map, chain(len, alone));
            for (width, height) in [(900., 500.), (300., 700.)] {
                let spots = map.fit(width, height, 120.);
                for (i, p) in spots.iter().enumerate() {
                    assert!((-0.01..=width + 0.01).contains(&p.0), "{p:?}");
                    assert!((-0.01..=height + 0.01).contains(&p.1), "{p:?}");
                    assert!(!spots[..i].contains(p));
                }
            }
        }
    }

    #[test]
    fn separate_groups_stay_apart_and_loose_notes_go_around_them() {
        let star = |hub: usize| (1..12).map(move |i| (hub, hub + i));
        let nodes = (0..44)
            .map(|id| Node {
                id,
                degree: 1,
                x: 0.,
                y: 0.,
            })
            .collect();
        let map = arrange(nodes, star(0).chain(star(12)).collect());
        let far = |a: usize, b: usize| {
            let (a, b) = (&map.nodes[a], &map.nodes[b]);
            (a.x - b.x).hypot(a.y - b.y)
        };
        let reach = (1..12).map(|i| far(0, i)).fold(0., f32::max);
        assert!(far(0, 12) > 1.5 * reach);
        let edge = (0..24).map(|i| map.nodes[i].x.abs()).fold(0., f32::max);
        assert!((24..44).any(|i| map.nodes[i].x.abs() > edge));
        for loose in 24..44 {
            assert!((0..24).all(|i| far(loose, i) > 0.5));
        }
    }
}
