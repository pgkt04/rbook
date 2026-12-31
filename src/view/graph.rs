use std::collections::BTreeMap;
use std::fmt::Write;

use tern_sdk::ui::{self, Node, html};
use tern_sdk::{Event, Key};
use unicode_width::UnicodeWidthStr;

use super::{App, Host, Layout, Msg, muted, stem};
use crate::graph::{Camera, Scope, Sheet, Side};

// A sheet reaches the host at once, but a frame waits its turn. So a note's place is
// made of classes that never change, a coarse and a fine step each way.
const STEPS: u16 = 128;
const GRID: u16 = STEPS * STEPS;

pub const MIDDLE: (f32, f32) = (0.5, 0.5);
// The highest power of `Camera::STEP` drawn.
pub const TOP: i32 = 5;
// How far apart the places a double click can zoom in at are, unless that makes too many.
const CELL: f32 = 150.;
const CELLS: f32 = 600.;
// A host looks at the style of every element again at each step of a map. Where the
// terminal's mouse moves the map a note need not be one to be clicked, so past this many
// they are part of the drawing, and only those with a name to show are elements too.
const CROWD: usize = 120;

fn level(camera: Camera) -> i32 {
    let level = camera.zoom.log(Camera::STEP).round() as i32;
    level.min(TOP)
}

// The highest zoom drawn that is not past the camera's, so that names have the room
// they were given.
pub fn level_under(camera: Camera) -> i32 {
    let level = (camera.zoom.log(Camera::STEP) + 0.001).floor() as i32;
    level.min(TOP)
}

pub fn zoom_at(level: i32) -> f32 {
    Camera::STEP.powi(level)
}

// Zooms in whole steps only, so there are few drawings to make and keep.
pub fn settle(camera: Camera) -> Camera {
    camera.zoom_to(Camera::STEP.powi(level(camera)), MIDDLE)
}

// Where the host says the plane rests, unless it was scrolled at another zoom.
pub fn seen(camera: Camera, event: &Event) -> Option<Camera> {
    if event.name() != "scroll" {
        return None;
    }
    let value = event.raw().get("value")?;
    let at = |name| value.get(name)?.as_f64();
    let side = |of, name| value.get(of)?.get(name)?.as_f64().filter(|side| *side > 0.);
    let (width, height) = (side("view", "w")?, side("view", "h")?);
    let (across, down) = (side("content", "w")?, side("content", "h")?);
    let same = (across / width / f64::from(camera.zoom) - 1.).abs() < 0.05;
    same.then_some(camera.look_at(
        ((at("left")? + width / 2.) / across) as f32,
        ((at("top")? + height / 2.) / down) as f32,
    ))
}

pub fn extent(event: &Event) -> (f64, f64) {
    let view = event.raw().get("value").and_then(|value| value.get("view"));
    let side = |name| view?.get(name)?.as_f64();
    (side("w").unwrap_or(0.), side("h").unwrap_or(0.))
}

const SIDES: [&str; 4] = ["up", "down", "left", "right"];

// The node just past the edge of the view that an arrow key points at.
pub fn beyond(scope: Scope, key: &Key) -> Option<String> {
    let side = SIDES.into_iter().find(|side| key.name == *side)?;
    key.typed()
        .is_none()
        .then(|| node(scope, &format!("frame.{side}")))
}

pub fn key(scope: Scope) -> &'static str {
    match scope {
        Scope::Local => "local",
        Scope::All => "all",
    }
}

pub fn node(scope: Scope, name: &str) -> String {
    format!("main.{}.view.plane.{name}", key(scope))
}

pub fn stylesheet(host: Host) -> String {
    let mut css = String::from(include_str!("graph.css"));
    for i in 0..=STEPS {
        for name in ["x", "u", "y", "v"] {
            write!(css, ".{name}{i}{{--{name}:{i}}}").unwrap();
        }
    }
    for half in 2..=26 {
        write!(css, ".d{half}{{width:{half}px;height:{half}px}}").unwrap();
    }
    for level in 0..=TOP {
        let zoom = Camera::STEP.powi(level);
        if host.reports {
            write!(css, ".z{level}{{--zoom:{zoom}}}").unwrap();
        } else {
            // rsttyd makes a changed node anew, and a new view would forget where it was.
            // So a mark beside it has the zoom. An animation of another name starts at
            // every zoom, to hold the middle only until the plane has grown.
            write!(
                css,
                ".net:has(> .z{level}){{--zoom:{zoom}}}\
                 @keyframes hold{level}{{from,to{{scroll-snap-type:both mandatory}}}}\
                 .net:has(> .z{level}:not(.jump)) > .view{{animation:hold{level} 340ms}}"
            )
            .unwrap();
        }
    }
    css
}

const TINTS: [&str; 8] = [
    "#5b9dff", "#f0954a", "#46c08a", "#b283f5", "#ec6fa3", "#36b6c6", "#d6ae3c", "#e5695e",
];
// Tern draws an SVG without a theme color twice, to find what ground it reads on.
const PLAIN: &str = "var(--muted, #8c97aa)";
// A note in no folder, as in the sheet.
const BARE: &str = "#8c97aa";

// The links are drawn under the notes. The drawing stretches with the plane, but its
// lines keep their width. As the zoom grows a crowd fades behind the open note's own
// links. rsttyd shows a new drawing late, so there the own links are a second one and
// the sheet fades the first; Tern does not show a second one.
pub struct Plot {
    pub scope: Scope,
    pub links: Vec<String>,
    pub(super) dots: Vec<Dot>,
    pub(super) size: (f32, f32),
    crowd: bool,
}

pub(super) struct Dot {
    pub(super) id: usize,
    class: String,
    named: bool,
    // A share of the map each way.
    pub(super) at: (f32, f32),
    pub(super) radius: f32,
}

impl Plot {
    pub fn new(app: &App, host: Host, scope: Scope, view: (f32, f32), zoom: f32) -> Plot {
        let map = app.map(scope);
        let graph = app.graph();
        let current = app.current_id();
        let is_current = |i: usize| Some(map.nodes[i].id) == current;
        let near = current.map_or(&[][..], |id| graph.neighbors(id));
        let size = (view.0 * zoom, view.1 * zoom);
        let count = map.nodes.len();
        let room = ((view.0 * view.1 / count.max(1) as f32).sqrt() / 48.).clamp(0.55, 1.);
        // Dots grow far less than the plane, or they would leave no room for names.
        let grown = (room * zoom.powf(0.2)).min(1.);
        let (side, end) = if app.narrow() { (22., 26.) } else { (56., 30.) };
        let long = if count > 60 { 110. } else { 185. };
        let fitted: Vec<_> = map
            .fit(view.0 - 2. * side, view.1 - 2. * end, long)
            .into_iter()
            .map(|(x, y)| (snap(x + side, view.0), snap(y + end, view.1)))
            .collect();
        let spots: Vec<_> = fitted.iter().map(|(x, y)| (x * zoom, y * zoom)).collect();
        let radius = |degree: usize, scale: f32| {
            let full = match degree {
                0 => 2. * scale,
                degree => ((2.4 + 1.7 * (degree as f32).sqrt()) * scale).min(13.),
            };
            (2. * full).round().max(2.) / 2.
        };
        let radii: Vec<_> = map.nodes.iter().map(|n| radius(n.degree, grown)).collect();
        let mut order: Vec<_> = (0..count).collect();
        order.sort_unstable_by_key(|&i| {
            let node = &map.nodes[i];
            let away = !is_current(i) && near.binary_search(&node.id).is_err();
            (!is_current(i), away, std::cmp::Reverse(node.degree), i)
        });
        if count > 60 {
            order.retain(|&i| is_current(i) || (map.nodes[i].degree + 1) as f32 * zoom > 3.);
            order.truncate((size.0 * size.1 / 14_000.) as usize);
        }
        let sheet = Sheet {
            size,
            spots: &spots,
            radii: &radii,
            solid: 4.5,
            line: 17.,
            gap: (6., 3.),
        };
        let name = |i: usize| stem(&app.vault.notes()[map.nodes[i].id]);
        let mut named = vec![None; count];
        for label in sheet.label(map, order, |i| (name(i).width() as f32 * 6.7).min(180.)) {
            named[label.node] = Some(label.side);
        }
        if let Some(here) = (0..count).find(|&i| is_current(i)) {
            named[here].get_or_insert(Side::Above);
        }
        let mut dots = Vec::with_capacity(count);
        for (i, node) in map.nodes.iter().enumerate() {
            let (x, y) = (step(spots[i].0, size.0), step(spots[i].1, size.1));
            let mut class = format!("dot {} d{}", place(x, y), 2. * radii[i]);
            if let Some(tint) = graph.tint(node.id) {
                write!(class, " t{tint}").unwrap();
            }
            if is_current(i) {
                class.push_str(" here");
            } else if radii[i] > 7. {
                class.push_str(" hub");
            }
            if named[i].is_some() {
                class.push_str(" named");
            }
            class.push_str(match named[i] {
                Some(Side::Above) => " above",
                Some(Side::Left) => " left",
                Some(Side::Right) => " right",
                Some(Side::Below) => " below",
                None if spots[i].0 < size.0 / 2. => " right",
                None => " left",
            });
            dots.push(Dot {
                id: node.id,
                class,
                named: named[i].is_some(),
                at: (spots[i].0 / size.0, spots[i].1 / size.1),
                radius: radii[i],
            });
        }
        let tints: Vec<_> = map.nodes.iter().map(|n| graph.tint(n.id)).collect();
        let lit = |a, b| scope == Scope::All && (is_current(a) || is_current(b));
        let fade = if count > 60 { 0.1 + 0.9 / zoom } else { 1. };
        let fade = host.reports.then_some(fade);
        let crowd = host.charted(app) && count > CROWD;
        // Tern shapes the lines again in every frame if they are to keep their width. A map
        // that the mouse moves has a drawing for each zoom, so there they have the width for
        // it: between two zooms they are a fifth off at most.
        let pen = (host.reports && host.charted(app)).then_some(1.2 * zoom);
        // The one drawing rsttyd gets has them as they are at the first zoom.
        let wide = |i: usize| match pen {
            Some(_) => radii[i],
            None => radius(map.nodes[i].degree, room),
        };
        let marks = crowd.then(|| marks(&fitted, &tints, wide, pen));
        Plot {
            scope,
            links: links(&map.edges, &fitted, view, &tints, lit, (fade, pen), marks),
            dots,
            size: view,
            crowd,
        }
    }
}

fn place(x: u16, y: u16) -> String {
    format!(
        "x{} u{} y{} v{}",
        x / STEPS,
        x % STEPS,
        y / STEPS,
        y % STEPS
    )
}

fn step(at: f32, full: f32) -> u16 {
    (at / full * f32::from(GRID)).round() as u16
}

// The links must end where the grid puts the notes.
fn snap(at: f32, full: f32) -> f32 {
    f32::from(step(at, full)) * full / f32::from(GRID)
}

// The folders of the notes in a map, with their tints.
fn legend(app: &App, scope: Scope) -> impl Iterator<Item = (usize, &str)> {
    let (graph, map) = (app.graph(), app.map(scope));
    let folders = graph.folders().iter().map(String::as_str).enumerate();
    folders.filter(move |(tint, _)| map.nodes.iter().any(|n| graph.tint(n.id) == Some(*tint)))
}

fn legend_lines(app: &App, scope: Scope, room: f64) -> f64 {
    let (mut lines, mut used) = (0., room);
    for (_, folder) in legend(app, scope) {
        let wide = folder.width() as f64 * 6.7 + 21.;
        if used + wide > room {
            (lines, used) = (lines + 1., 0.);
        }
        used += wide;
    }
    lines
}

// The room between the head and the dock. The drawing stretches over the
// little this is off by.
pub fn size(app: &App, host: Host, scope: Scope) -> (f32, f32) {
    let widest = match host.layout {
        Layout::Split => f64::INFINITY,
        Layout::Row => 880.,
    };
    let width = (f64::from(app.cols) * app.cell_w - 24.).min(widest);
    let taken = if app.narrow() {
        208. + 25. * legend_lines(app, scope, width)
    } else {
        170.
    };
    let height = f64::from(app.rows) * app.cell_h - taken;
    (width.max(240.) as f32, height.max(200.) as f32)
}

fn stroke(wide: f32, pen: Option<f32>) -> String {
    match pen {
        Some(scale) => format!("stroke-width=\"{:.3}\"", wide / scale),
        None => format!("stroke-width=\"{wide}\" vector-effect=\"non-scaling-stroke\""),
    }
}

// Notes as points of round lines, whose width the stretched drawing keeps.
fn marks(
    spots: &[(f32, f32)],
    tints: &[Option<usize>],
    radius: impl Fn(usize) -> f32,
    pen: Option<f32>,
) -> String {
    let mut paths = BTreeMap::<_, String>::new();
    for (i, (x, y)) in spots.iter().enumerate() {
        let wide = (2. * radius(i)) as u32;
        let path = paths.entry((wide, tints[i])).or_default();
        write!(path, "M{x:.2} {y:.2}h.01").unwrap();
    }
    let mut svg = String::new();
    for ((wide, tint), path) in paths {
        let color = tint.map_or(BARE, |tint| TINTS[tint]);
        write!(
            svg,
            "<path d=\"{path}\" stroke=\"{color}\" stroke-linecap=\"round\" {}/>",
            stroke(wide as f32, pen)
        )
        .unwrap();
    }
    svg
}

fn links(
    edges: &[(usize, usize)],
    spots: &[(f32, f32)],
    (width, height): (f32, f32),
    tints: &[Option<usize>],
    lit: impl Fn(usize, usize) -> bool,
    (fade, pen): (Option<f32>, Option<f32>),
    marks: Option<String>,
) -> Vec<String> {
    let between = TINTS.len();
    let mut paths = vec![String::new(); TINTS.len() + 1];
    let mut bright = vec![String::new(); TINTS.len() + 1];
    for &(a, b) in edges {
        let shared = tints[a].filter(|_| tints[a] == tints[b]);
        let tint = shared.or(tints[a]).or(tints[b]);
        let path = if lit(a, b) {
            &mut bright[tint.unwrap_or(between)]
        } else {
            &mut paths[shared.unwrap_or(between)]
        };
        let (from, to) = (spots[a], spots[b]);
        write!(path, "M{:.2} {:.2}L{:.2} {:.2}", from.0, from.1, to.0, to.1).unwrap();
    }
    let few = edges.len() < 60;
    let drawing = |layers: &[(&[String], f32, f32)], marks: &str| {
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
             viewBox=\"0 0 {width} {height}\" preserveAspectRatio=\"none\" fill=\"none\" \
             stroke=\"{PLAIN}\">"
        );
        for (paths, line, opacity) in layers {
            for (tint, path) in paths
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, p)| !p.is_empty())
            {
                let color = TINTS.get(tint).unwrap_or(&PLAIN);
                write!(
                    svg,
                    "<path d=\"{path}\" stroke=\"{color}\" stroke-opacity=\"{opacity}\" {}/>",
                    stroke(*line, pen)
                )
                .unwrap();
            }
        }
        svg.push_str(marks);
        svg.push_str("</svg>");
        svg
    };
    let opacity = if few { 0.6 } else { 0.38 } * fade.unwrap_or(1.);
    let passing = (&paths[..], 1.1, opacity);
    let own = (&bright[..], 1.5, 0.8);
    let alone = marks.is_none() && bright.iter().all(String::is_empty);
    let marks = marks.unwrap_or_default();
    if fade.is_some() || alone {
        vec![drawing(&[passing, own], &marks)]
    } else {
        vec![drawing(&[passing], ""), drawing(&[own], &marks)]
    }
}

// Where the program last put the view: the host is shown the eye, which is as large as
// the view, to scroll there. Only a jump there may leave the middle.
#[derive(Clone, Copy)]
pub struct Aim {
    pub camera: Camera,
    pub jump: bool,
}

// `free`: the map moves without a frame, so the sheet has the zoom, not the buttons.
pub(super) fn controls(app: &App, plot: &Plot, free: bool) -> Node<Msg> {
    let map = app.map(plot.scope);
    let scope = |label: &str, key: &str, scope: Scope| {
        ui::button(label)
            .key(key)
            .size("sm")
            .on(plot.scope == scope)
            .on_click(Msg::Graph(scope))
    };
    let mut controls = ui::row()
        .key("scope")
        .role("rbook.scope")
        .align("center")
        .gap("sm")
        .wrap(true)
        .child(scope("Local", "local", Scope::Local).disabled(app.note.is_none()))
        .child(scope("All", "all", Scope::All));
    if !app.narrow() {
        let count = format!("{} notes · {} links", map.nodes.len(), map.edges.len());
        controls = controls.child(muted("count", count));
    } else {
        controls = controls.child(zooms(app.camera, free));
    }
    let folders = legend(app, plot.scope).map(|(tint, folder)| {
        html::span(folder)
            .key(format!("t{tint}"))
            .class(format!("folder t{tint}"))
    });
    let class = if app.narrow() {
        "folders below"
    } else {
        "folders"
    };
    controls = controls.child(html::div().key("folders").class(class).children(folders));
    if !app.narrow() {
        controls = controls.child(zooms(app.camera, free));
    }
    controls.into()
}

pub(super) fn pictures(host: Host, plot: &Plot, links: &[String]) -> Vec<Node<Msg>> {
    let crowd = if !host.reports && plot.dots.len() > 60 {
        "rbook.links.crowd"
    } else {
        "rbook.links"
    };
    let kinds = [
        ("links", crowd, "Links between the notes"),
        ("own", "rbook.links", "Links of the open note"),
    ];
    kinds
        .into_iter()
        .zip(links)
        .map(|((key, role, alt), blob)| {
            ui::image()
                .key(key)
                .role(role)
                .blob(blob.as_str())
                .alt(alt)
                .w(f64::from(plot.size.0))
                .h(f64::from(plot.size.1))
                .into()
        })
        .collect()
}

impl Plot {
    // The note under the pointer if it is only drawn, and must be an element to stand out.
    pub fn apart(&self, over: Option<usize>) -> Option<usize> {
        let drawn = |id: &usize| self.dots.iter().any(|dot| dot.id == *id && !dot.named);
        over.filter(|id| self.crowd && drawn(id))
    }
}

pub(super) fn dots(app: &App, plot: &Plot, apart: Option<usize>) -> Vec<Node<Msg>> {
    let notes = app.vault.notes();
    let shown = |dot: &&Dot| !plot.crowd || dot.named || Some(dot.id) == apart;
    let dots = plot.dots.iter().filter(shown).map(|dot| {
        let path = &notes[dot.id];
        html::el("button")
            .key(format!("n{}", dot.id))
            .class(dot.class.as_str())
            .attr("data-name", stem(path))
            .aria(path.as_str())
            .on_click(Msg::OpenNode(dot.id))
            .into()
    });
    dots.collect()
}

pub fn body(app: &App, host: Host, plot: &Plot, links: &[String], aim: Aim) -> [Node<Msg>; 2] {
    let half = 0.5 / aim.camera.zoom;
    let eye = place(step(aim.camera.x - half, 1.), step(aim.camera.y - half, 1.));
    let eye = html::div().key("eye").class(format!("eye {eye}"));
    let zoom = format!("z{}", level(app.camera));
    let mut plane = html::div().key("plane").child(eye);
    if host.reports {
        plane = plane.class(format!("plane {zoom}"));
    } else {
        let sides = SIDES.map(|side| html::div().key(side).class(side));
        let strips = [("col", "x"), ("row", "y")];
        let strips = strips.into_iter().flat_map(|(kind, way)| {
            (0..=STEPS).map(move |i| {
                html::div()
                    .key(format!("{way}{i}"))
                    .class(format!("{kind} {way}{i}"))
            })
        });
        plane = plane
            .class("plane")
            .child(html::div().key("frame").class("frame").children(sides))
            .child(html::div().key("strips").class("strips").children(strips));
    }
    let plane = plane
        .children(pictures(host, plot, links))
        .child(ground(app.camera, host, plot.size))
        .children(dots(app, plot, None));
    let view: Node<Msg> = if host.reports {
        let view = ui::scroll().key("view").role("rbook.view");
        view.prop("report", true).child(plane).into()
    } else {
        html::div().key("view").class("view").child(plane).into()
    };
    // Swap the whole plot on scope changes rather than diffing unrelated notes.
    let mut net = html::div().key(key(plot.scope)).class("net");
    if !host.reports {
        let mark = if aim.jump { zoom + " jump" } else { zoom };
        net = net.child(html::div().key("mark").class(mark));
    }
    [controls(app, plot, false), net.child(view).into()]
}

// A double click names the node it hit and no more, so the ground is made of cells.
fn ground(camera: Camera, host: Host, size: (f32, f32)) -> Node<Msg> {
    let size = (size.0 * camera.zoom, size.1 * camera.zoom);
    let cell = CELL.max((size.0 * size.1 / CELLS).sqrt());
    let across = (size.0 / cell).ceil() as usize;
    let down = (size.1 / cell).ceil() as usize;
    let look = |column: usize, row: usize| {
        let x = (column as f32 + 0.5) / across as f32;
        let y = (row as f32 + 0.5) / down as f32;
        let zoom = camera.zoom * Camera::STEP;
        if host.reports {
            camera.zoom_to(zoom, camera.project((x, y), (1., 1.)))
        } else {
            camera.zoom_to(zoom, MIDDLE).look_at(x, y)
        }
    };
    let rows = (0..down).map(|row| {
        let cells = (0..across).map(|column| {
            html::div()
                .key(format!("c{column}"))
                .class("cell")
                .on_dblclick(Msg::Look(look(column, row)))
        });
        html::div()
            .key(format!("r{row}"))
            .class("cells")
            .children(cells)
    });
    html::div()
        .key("ground")
        .class("ground")
        .children(rows)
        .into()
}

fn zooms(camera: Camera, free: bool) -> Node<Msg> {
    let button = |label: &str, key: &str, aria: &str| {
        ui::button(label)
            .key(key)
            .variant("quiet")
            .size("sm")
            .aria(aria)
    };
    let (out, top) = (level(camera) == 0, level(camera) == TOP);
    let (out, top) = (out && !free, top && !free);
    let now = if free {
        String::new()
    } else {
        format!("{:.0}%", camera.zoom * 100.)
    };
    html::div()
        .key("zoom")
        .class("zooms")
        .child(
            button("−", "out", "Zoom out")
                .disabled(out)
                .on_click(Msg::Zoom(1. / Camera::STEP)),
        )
        .child(html::span(now).key("now").class("now"))
        .child(
            button("+", "in", "Zoom in")
                .disabled(top)
                .on_click(Msg::Zoom(Camera::STEP)),
        )
        .child(
            button("Fit", "fit", "Show the whole graph")
                .disabled(out)
                .on_click(Msg::Look(Camera::HOME)),
        )
        .into()
}
