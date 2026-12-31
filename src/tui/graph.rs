use std::cmp::Reverse;
use std::collections::HashSet;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use ratatui::widgets::canvas::{self, Canvas};
use unicode_width::UnicodeWidthStr;

use super::draw::{columns, cut_right};
use super::{ACCENT, Command, MUTED, Msg, STRONG, Tui};
use crate::graph::{Camera, Map, Scope, Sheet};
use crate::view;

const TINTS: [Color; 8] = [
    Color::Blue,
    Color::Yellow,
    Color::Green,
    Color::Magenta,
    Color::LightRed,
    Color::Cyan,
    Color::LightYellow,
    Color::Red,
];
const LONGEST: usize = 26;
// The most links a picked note keeps when some of them leave the view.
const MANY: usize = 20;

// A cell is about twice as tall as it is wide.
const TALL: f32 = 2.1;

// Where a fitted map lies in an area: its corner and its size, with room around it for
// names. Never empty, so that shares of it are numbers.
fn frame(area: Rect) -> ((f32, f32), (f32, f32)) {
    let side = (area.width / 10).min(12);
    let top = area.height.saturating_sub(1).min(1);
    let width = f32::from(area.width.saturating_sub(2 * side + 1));
    let height = f32::from(area.height.saturating_sub(3));
    (
        (f32::from(area.x + side), f32::from(area.y + top)),
        (width.max(0.01), height.max(0.01)),
    )
}

fn middle(area: Rect) -> Position {
    Position::new(area.x + area.width / 2, area.y + area.height / 2)
}

type Cell = (i32, i32);

fn cell(at: Position) -> Cell {
    (at.x.into(), at.y.into())
}

fn shown((x, y): Cell, area: Rect) -> Option<Position> {
    let at = Position::new(x.try_into().ok()?, y.try_into().ok()?);
    area.contains(at).then_some(at)
}

// The cell of every note, those outside the area too.
fn place(map: &Map, area: Rect, camera: Camera) -> Vec<Cell> {
    let ((left, top), (width, height)) = frame(area);
    let size = (width, height * TALL);
    let link = if map.nodes.len() > 60 { 12. } else { 22. };
    let mut taken = HashSet::new();
    map.fit(size.0, size.1, link)
        .into_iter()
        .map(|spot| {
            let (x, y) = camera.project(spot, size);
            let at = ((left + x).round() as i32, (top + y / TALL).round() as i32);
            if shown(at, area).is_none() {
                return at;
            }
            let free = nearby(at)
                .find(|&at| shown(at, area).is_some() && !taken.contains(&at))
                .unwrap_or(at);
            taken.insert(free);
            free
        })
        .collect()
}

// The cell itself, then those around it, so that notes do not hide each other.
fn nearby((x, y): Cell) -> impl Iterator<Item = Cell> {
    (0i32..4).flat_map(move |reach| {
        (-reach..=reach)
            .flat_map(move |dy| (-reach..=reach).map(move |dx| (dx, dy)))
            .filter(move |(dx, dy)| dx.abs().max(dy.abs()) == reach)
            .map(move |(dx, dy)| (x + dx, y + dy))
    })
}

// The note drawn at a cell or right beside it. Of notes that share a cell, the last shows.
fn hit(spots: &[Cell], area: Rect, at: Position) -> Option<usize> {
    let (x, y) = cell(at);
    spots
        .iter()
        .enumerate()
        .filter(|&(_, &spot)| spot.1 == y && shown(spot, area).is_some())
        .map(|(i, spot)| ((spot.0 - x).abs(), Reverse(i)))
        .filter(|(away, _)| *away <= 1)
        .min()
        .map(|(_, Reverse(i))| i)
}

// The part of a link inside a plot of this size, from an end that is in it.
fn cut(from: (f64, f64), to: (f64, f64), size: (f64, f64)) -> (f64, f64) {
    let share = |from: f64, to: f64, size: f64| {
        if to < 0. {
            from / (from - to)
        } else if to > size {
            (size - from) / (to - from)
        } else {
            1.
        }
    };
    let share = share(from.0, to.0, size.0).min(share(from.1, to.1, size.1));
    (
        (from.0 + (to.0 - from.0) * share).clamp(0., size.0),
        (from.1 + (to.1 - from.1) * share).clamp(0., size.1),
    )
}

struct Link {
    ends: [(f64, f64); 2],
    long: i32,
    whole: bool,
}

// Links with an end in the area, in its cells, cut off at its border.
fn links(edges: &[&(usize, usize)], spots: &[Cell], area: Rect) -> Vec<Link> {
    let size = (f64::from(area.width), f64::from(area.height));
    let spot = |i: usize| {
        let (x, y) = spots[i];
        (
            f64::from(x - i32::from(area.x)) + 0.5,
            f64::from(y - i32::from(area.y)) + 0.5,
        )
    };
    edges
        .iter()
        .filter_map(|&&(a, b)| {
            let (from, to) = if shown(spots[a], area).is_some() {
                (spot(a), spot(b))
            } else if shown(spots[b], area).is_some() {
                (spot(b), spot(a))
            } else {
                return None;
            };
            Some(Link {
                ends: [from, cut(from, to, size)],
                whole: shown(spots[a], area).is_some() && shown(spots[b], area).is_some(),
                long: (spots[a].0 - spots[b].0)
                    .abs()
                    .max((spots[a].1 - spots[b].1).abs()),
            })
        })
        .collect()
}

// Too many links fill the screen with dots and show nothing. Those that end in the view,
// and of them the short ones within a group, say the most for the room they take.
fn telling(link: &Link) -> (bool, i32) {
    (!link.whole, link.long)
}

fn thin(links: &mut Vec<Link>, mut ink: f64) {
    links.sort_by_key(telling);
    links.retain(|link| {
        let [from, to] = link.ends;
        ink -= (from.0 - to.0).abs().max((from.1 - to.1).abs());
        ink >= 0.
    });
}

// Takes the links out of a cell, so that they do not touch what stands beside it.
fn wipe(buf: &mut Buffer, area: Rect, (x, y): Cell) {
    if let Some(at) = shown((x, y), area)
        && buf[at]
            .symbol()
            .starts_with(|dots| ('\u{2800}'..='\u{28ff}').contains(&dots))
    {
        buf[at].reset();
    }
}

impl Tui {
    fn places(&self, scope: Scope) -> Vec<Cell> {
        place(self.app.map(scope), self.panes.note, self.app.camera)
    }

    // A name stands for its note, and hides the minor ones it covers.
    fn under(&self, spots: &[Cell], at: Position) -> Option<usize> {
        self.names
            .iter()
            .find(|(name, _)| name.contains(at))
            .map(|&(_, i)| i)
            .or_else(|| hit(spots, self.panes.note, at))
    }

    pub(super) fn node_at(&self, scope: Scope, at: Position) -> Command {
        let spots = self.places(scope);
        self.under(&spots, at).map_or(Command::Nothing, |i| {
            Command::Send(Msg::OpenNode(self.app.map(scope).nodes[i].id))
        })
    }

    // The closest note in a direction, one straight ahead before one off to the side.
    pub(super) fn node_toward(&self, scope: Scope, (dx, dy): (f32, f32)) -> Command {
        let area = self.panes.note;
        let spots = self.places(scope);
        let Some(&from) = spots.get(self.node) else {
            return Command::Nothing;
        };
        let away = |from: Cell, to: Cell| ((to.0 - from.0) as f32, (to.1 - from.1) as f32 * TALL);
        // Once the picked note is dragged out of sight, moving starts over in the view.
        if shown(from, area).is_none() {
            let middle = cell(middle(area));
            let far = |&i: &usize| {
                let (x, y) = away(middle, spots[i]);
                x.hypot(y)
            };
            let central = (0..spots.len())
                .filter(|&i| shown(spots[i], area).is_some())
                .min_by(|a, b| far(a).total_cmp(&far(b)));
            if let Some(i) = central {
                return Command::Pick(i);
            }
        }
        let cost = |to: Cell| {
            let (x, y) = away(from, to);
            let (ahead, aside) = (x * dx + y * dy, (x * dy - y * dx).abs());
            (ahead > 0.).then_some(ahead + 2.5 * aside)
        };
        spots
            .iter()
            .enumerate()
            .filter_map(|(i, &to)| Some((cost(to)?, i)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(Command::Nothing, |(_, i)| Command::Pick(i))
    }

    // Zooms with what is under the pointer staying there.
    pub(super) fn zoom_at(&self, scope: Scope, by: f32, at: Position) -> Command {
        let spots = self.places(scope);
        let held = self.under(&spots, at);
        self.zoom(scope, by, at, held.map(|i| (i, spots[i])))
    }

    pub(super) fn zoom_picked(&self, scope: Scope, by: f32) -> Command {
        let area = self.panes.note;
        let spot = self.places(scope)[self.node];
        match shown(spot, area) {
            Some(at) => self.zoom(scope, by, at, Some((self.node, spot))),
            None => self.zoom(scope, by, middle(area), None),
        }
    }

    fn zoom(&self, scope: Scope, by: f32, at: Position, held: Option<(usize, Cell)>) -> Command {
        let area = self.panes.note;
        let ((left, top), (width, height)) = frame(area);
        let share = (
            (f32::from(at.x) - left) / width,
            (f32::from(at.y) - top) / height,
        );
        let zoom = self.app.camera.zoom * by;
        let zoom = if zoom < 1.05 { 1. } else { zoom };
        let mut camera = self.app.camera.zoom_to(zoom, share);
        // In a crowd a note stands beside its own cell, and where depends on the view.
        if let Some((i, was)) = held {
            for _ in 0..4 {
                let now = place(self.app.map(scope), area, camera)[i];
                if now == was {
                    break;
                }
                camera = camera.pan((
                    (now.0 - was.0) as f32 / width,
                    (now.1 - was.1) as f32 / height,
                ));
            }
        }
        Command::Send(Msg::Look(camera))
    }

    // The view when what was at `from` is dragged to `to`, unless no note is left in it.
    pub(super) fn dragged(
        &self,
        scope: Scope,
        camera: Camera,
        from: Position,
        to: Position,
    ) -> Option<Camera> {
        let area = self.panes.note;
        let (_, (width, height)) = frame(area);
        let camera = camera.pan((
            (f32::from(from.x) - f32::from(to.x)) / width,
            (f32::from(from.y) - f32::from(to.y)) / height,
        ));
        place(self.app.map(scope), area, camera)
            .into_iter()
            .any(|spot| shown(spot, area).is_some())
            .then_some(camera)
    }

    // The view moved just enough to keep the picked note off its edge.
    pub(super) fn following(&self, scope: Scope) -> Camera {
        let area = self.panes.note;
        if area.is_empty() {
            return self.app.camera;
        }
        let (_, (width, height)) = frame(area);
        let (x, y) = self.places(scope)[self.node];
        let past = |at: i32, start: u16, end: u16, edge: u16| {
            let inside = at.clamp((start + edge).into(), (end - 1 - edge).into());
            (at - inside) as f32
        };
        self.app.camera.pan((
            past(x, area.x, area.right(), area.width / 8) / width,
            past(y, area.y, area.bottom(), area.height / 6) / height,
        ))
    }

    pub(super) fn graph_trail(&self, scope: Scope) -> Vec<(String, Option<String>)> {
        let node = &self.app.map(scope).nodes[self.node];
        let path = &self.app.vault.notes()[node.id];
        let mut steps: Vec<_> = view::steps(&self.app, crate::vault::parent(path))
            .into_iter()
            .map(|step| (step.label, None))
            .collect();
        steps.push((view::stem(path).to_owned(), None));
        steps
    }

    fn legend(&self, map: &Map, scope: Scope) -> Line<'_> {
        let tab =
            |label: &'static str, on: bool| Span::styled(label, if on { ACCENT } else { MUTED });
        let mut line = Line::from(vec![
            tab("This note", scope == Scope::Local),
            Span::styled(" · ", MUTED),
            tab("All notes", scope == Scope::All),
            Span::styled(
                format!("   {} notes, {} links ", map.nodes.len(), map.edges.len()),
                MUTED,
            ),
        ]);
        let graph = self.app.graph();
        for (tint, folder) in graph.folders().iter().enumerate() {
            if map.nodes.iter().any(|n| graph.tint(n.id) == Some(tint)) {
                line.push_span(Span::styled("  ● ", Style::new().fg(TINTS[tint])));
                line.push_span(Span::styled(folder.as_str(), MUTED));
            }
        }
        line
    }

    // Draws the graph and tells where the names of its notes ended up.
    pub(super) fn graph(&self, buf: &mut Buffer, title: Rect, scope: Scope) -> Vec<(Rect, usize)> {
        let map = self.app.map(scope);
        let area = self.panes.note;
        let zoom = self.app.camera.zoom;
        if !title.is_empty() {
            let mut title = title;
            if zoom > 1. {
                let label = format!("{zoom:.1}x");
                let (rest, corner) = cut_right(title, columns(label.width()));
                buf.set_stringn(corner.x, corner.y, &label, corner.width.into(), ACCENT);
                title.width = rest.width.saturating_sub(2);
            }
            buf.set_line(title.x, title.y, &self.legend(map, scope), title.width);
        }
        if area.is_empty() {
            return Vec::new();
        }
        let graph = self.app.graph();
        let notes = self.app.vault.notes();
        let current = self.app.current_id();
        let picked = self.node;
        let near = graph.neighbors(map.nodes[picked].id);
        let spots = self.places(scope);
        let points: Vec<_> = spots.iter().map(|&spot| shown(spot, area)).collect();
        let seen = points.iter().flatten().count();
        let tint = |i: usize| {
            graph
                .tint(map.nodes[i].id)
                .map_or(Color::Reset, |t| TINTS[t])
        };
        let (lit, quiet): (Vec<_>, Vec<_>) = map
            .edges
            .iter()
            .partition(|&&(a, b)| a == picked || b == picked);
        let mut quiet = links(&quiet, &spots, area);
        let crowd = (40. / seen.max(1) as f64).clamp(0.25, 1.);
        thin(&mut quiet, f64::from(area.area()) / 3. * crowd);
        let mut lit = links(&lit, &spots, area);
        lit.sort_by_key(telling);
        let whole = lit.partition_point(|link| link.whole);
        lit.truncate(whole.max(MANY));
        let bright = graph
            .tint(map.nodes[picked].id)
            .map_or(Color::Reset, |t| TINTS[t]);
        Canvas::default()
            .marker(Marker::Braille)
            .x_bounds([0., f64::from(area.width)])
            .y_bounds([0., f64::from(area.height)])
            .paint(|ctx| {
                let mut draw = |links: &[Link], color| {
                    for &Link { ends: [a, b], .. } in links {
                        ctx.draw(&canvas::Line {
                            x1: a.0,
                            x2: b.0,
                            y1: f64::from(area.height) - a.1,
                            y2: f64::from(area.height) - b.1,
                            color,
                        });
                    }
                };
                draw(&quiet, Color::DarkGray);
                draw(&lit, bright);
            })
            .render(area, buf);
        for (i, node) in map.nodes.iter().enumerate() {
            let Some(at) = points[i] else { continue };
            let dot = match node.degree {
                0 => "·",
                1..=2 => "•",
                _ => "●",
            };
            let mut style = Style::new().fg(tint(i));
            if i == picked || near.binary_search(&node.id).is_ok() || node.degree > 8 {
                style = style.add_modifier(Modifier::BOLD);
            }
            buf[at].set_symbol(dot).set_style(style);
        }
        let mut order: Vec<_> = (0..map.nodes.len())
            .filter(|&i| points[i].is_some())
            .collect();
        order.sort_unstable_by_key(|&i| {
            let node = &map.nodes[i];
            (
                i != picked,
                Some(node.id) != current,
                near.binary_search(&node.id).is_err(),
                Reverse(node.degree),
                i,
            )
        });
        if seen > 60 {
            order.retain(|&i| i == picked || map.nodes[i].degree as f32 * zoom > 2.);
            order.truncate((area.area() as f32 / 150. * zoom * zoom) as usize);
        }
        let centers: Vec<_> = spots
            .iter()
            .map(|&(x, y)| {
                (
                    (x - i32::from(area.x)) as f32 + 0.5,
                    (y - i32::from(area.y)) as f32 + 0.5,
                )
            })
            .collect();
        // Names may cover the minor notes of a crowd, never one that has a name to show.
        let mut radii = vec![0.4; map.nodes.len()];
        for &i in &order {
            radii[i] = 0.5;
        }
        let sheet = Sheet {
            size: (area.width.into(), area.height.into()),
            spots: &centers,
            radii: &radii,
            solid: 0.5,
            line: 1.,
            gap: (0., 0.),
        };
        let name = |i: usize| view::stem(&notes[map.nodes[i].id]);
        let mut names = Vec::new();
        // With a blank cell on either side.
        for label in sheet.label(map, order, |i| (name(i).width().min(LONGEST) + 2) as f32) {
            let node = &map.nodes[label.node];
            let style = if label.node == picked {
                STRONG.add_modifier(Modifier::REVERSED)
            } else if Some(node.id) == current {
                STRONG
            } else if near.binary_search(&node.id).is_ok() {
                Style::new()
            } else {
                MUTED
            };
            let (x, y) = (label.x.round() as u16 + 1, label.y.round() as u16);
            let at = Position::new(area.x + x, area.y + y);
            if area.contains(at) {
                let room = usize::from(area.right() - at.x).min(LONGEST);
                buf.set_stringn(
                    at.x,
                    at.y,
                    name(label.node),
                    room,
                    Style::reset().patch(style),
                );
                let (x, y) = cell(at);
                let (dot, row) = spots[label.node];
                let wide = name(label.node).width().min(room) as u16;
                names.push((Rect::new(at.x, at.y, wide, 1), label.node));
                for beside in [
                    (x - 1, y),
                    (x + i32::from(wide), y),
                    (dot - 1, row),
                    (dot + 1, row),
                ] {
                    wipe(buf, area, beside);
                }
            }
        }
        if let Some(at) = points[picked] {
            buf[at].modifier.insert(Modifier::REVERSED);
        }
        // A blank between links in their color does not end a run of it, which saves a
        // third of what a frame sends.
        for at in area.positions() {
            let cell = &mut buf[at];
            if cell.symbol() == " " && cell.modifier.is_empty() {
                cell.fg = Color::DarkGray;
            }
        }
        names
    }
}
