use std::fmt::Write;

use tern_sdk::ui::{self, Node, html};

use super::graph::{self, Plot};
use super::{App, Host, Layout, Msg};
use crate::graph::Camera;
use crate::mouse::Report;

// The graph where the terminal's mouse moves it. A host reports the pointer only over
// its grid, never over a surface. So the page lies in the layer of a flow surface,
// which leaves the grid under it alive, and lets the pointer through at the map.
pub const SEARCH: &str = "layer.page.foot.0.find-row.search";
pub const STYLE: &str = include_str!("chart.css");

const HEAD_PX: f64 = 84.;
const FOOT_PX: f64 = 80.;
// How far past a dot's edge still counts as on it.
const REACH: f32 = 4.;

// The map takes whole rows of the grid, so that a report says where on it the pointer is.
struct Rows {
    all: f64,
    head: f64,
    foot: f64,
}

impl Rows {
    fn of(app: &App) -> Rows {
        let all = f64::from(app.rows).max(3.);
        let bar = |px: f64| (px / app.cell_h).ceil().min((all / 3.).floor());
        Rows {
            all,
            head: bar(HEAD_PX),
            foot: bar(FOOT_PX),
        }
    }

    fn map(&self) -> f64 {
        self.all - self.head - self.foot
    }
}

pub fn size(app: &App) -> (f32, f32) {
    let width = f64::from(app.cols) * app.cell_w;
    (width as f32, (Rows::of(app).map() * app.cell_h) as f32)
}

// rsttyd shows a flow surface that takes two rows or more. It reports no mouse on them,
// and counts them as one row in the reports from below. So the surface starts on the
// first row, under the head, and takes two.
pub fn make_room(app: &App, host: Host) -> String {
    match host.layout {
        Layout::Split => String::new(),
        Layout::Row => "\r\n".repeat(app.rows as usize) + "\x1b[H",
    }
}

// Where on the map's view a report is, as a share each way.
pub fn share(app: &App, host: Host, report: Report, window: (f64, f64)) -> (f32, f32) {
    let rows = Rows::of(app);
    let hidden = match host.layout {
        Layout::Split => 0.,
        Layout::Row => 1.,
    };
    let row = f64::from(report.y) / window.1 * rows.all + hidden;
    (
        (f64::from(report.x) / window.0) as f32,
        ((row - rows.head) / rows.map()) as f32,
    )
}

// The note whose dot is under a place in the view.
pub fn hit(plot: &Plot, camera: Camera, at: (f32, f32)) -> Option<usize> {
    let size = plot.size;
    let away = |spot: (f32, f32)| {
        let (x, y) = camera.project((spot.0 * size.0, spot.1 * size.1), size);
        (x - at.0 * size.0).hypot(y - at.1 * size.1)
    };
    plot.dots
        .iter()
        .map(|dot| (away(dot.at) - dot.radius.max(6.), dot.id))
        .filter(|(past, _)| *past <= REACH)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id)
}

// `window` is the grid's size in the pixels reports count in. Tern says a cell's width in
// whole pixels but may draw it narrower, so the width follows from the height. rsttyd
// gives its sheets the exact cell, on a scale where it is 16px high.
pub fn bars(app: &App, host: Host, window: (f64, f64)) -> String {
    let rows = Rows::of(app);
    let (left, top, wide, line) = match host.layout {
        Layout::Split => (
            "var(--tv-px, 0px)",
            "var(--tv-py, 0px)",
            format!(
                "calc({:.4} * var(--sf-grid-lh))",
                window.0 / window.1 * rows.all
            ),
            "var(--sf-grid-lh)".to_owned(),
        ),
        Layout::Row => {
            let zoom = format!("var(--sf-zoom, {})", app.cell_h / 16.);
            let cell_w = 16. * app.cell_w / app.cell_h;
            (
                "0px",
                "0px",
                format!("calc({} * var(--sf-cell-w, {cell_w}px) * {zoom})", app.cols),
                format!("16px * {zoom}"),
            )
        }
    };
    let (head, foot, map) = (rows.head, rows.foot, rows.map());
    let mut css = format!(
        ".page > .top{{height:calc({top} + {head} * {line})}}\
         .page > .foot{{height:calc({top} + {foot} * {line})}}\
         .page > .chart{{left:{left};width:{wide};\
         top:calc({top} + {head} * {line});height:calc({map} * {line})}}"
    );
    // Below the pane is the status line of rmux.
    if host.overlay {
        write!(
            css,
            ".page{{bottom:auto;height:calc({top} + {} * {line})}}\
             .page > .foot{{height:calc({foot} * {line})}}",
            rows.all
        )
        .unwrap();
    }
    // rsttyd reports no tap, so on a touch screen the notes take it. Tern refuses the query.
    if host.layout == Layout::Row {
        write!(
            css,
            ".sf-measure:has(> .stand){{padding:0 !important}}\
             .stand{{height:calc(1.5 * {line})}}\
             @media (pointer: coarse){{.map > .dot{{pointer-events:auto}}}}"
        )
        .unwrap();
    }
    for level in 0..=graph::TOP {
        write!(css, ".map.z{level}{{--zoom:{}}}", graph::zoom_at(level)).unwrap();
    }
    css
}

// Only this changes as the map moves.
pub fn look(camera: Camera) -> String {
    let full = 100. * camera.zoom;
    let slide = |middle: f32| 100. * (0.5 / camera.zoom - middle);
    format!(
        ".map{{width:{full:.3}%;height:{full:.3}%;transform:translate({:.4}%,{:.4}%)}}\
         .now::before{{content:\"{full:.0}%\"}}",
        slide(camera.x),
        slide(camera.y)
    )
}

pub fn over(app: &App, id: usize) -> Option<String> {
    let crate::app::Screen::Graph(scope) = app.screen else {
        return None;
    };
    let node = format!("[data-id=\"{}\"]", node(scope, id));
    Some(format!(
        "{node}{{z-index:3;transform:translate(-50%,-50%) scale(1.25)}}\
         {node}::after{{content:attr(data-name);max-width:none;padding:0 6px;\
         border-radius:5px;background:var(--paper);text-shadow:none;\
         box-shadow:0 0 0 1px rgb(from var(--tint, #8c97aa) r g b / 60%)}}"
    ))
}

fn node(scope: crate::graph::Scope, id: usize) -> String {
    format!("layer.page.{}.map.n{id}", graph::key(scope))
}

pub fn page(
    app: &App,
    host: Host,
    plot: &Plot,
    links: &[String],
    level: i32,
    apart: Option<usize>,
    [top, dock]: [Node<Msg>; 2],
) -> Node<Msg> {
    let map = html::div()
        .key("map")
        .class(format!("map z{level}"))
        .children(graph::pictures(host, plot, links))
        .children(graph::dots(app, plot, apart));
    let page = html::div()
        .key("page")
        .class("page")
        .child(
            html::div()
                .key(graph::key(plot.scope))
                .class("chart")
                .child(map),
        )
        .child(
            html::div()
                .key("top")
                .class("top")
                .child(top)
                .child(graph::controls(app, plot, true)),
        )
        .child(html::div().key("foot").class("foot").child(dock));
    ui::col().child(page).into()
}
