use std::fmt::Write;

use tern_sdk::ui::{self, Node, html};
use unicode_width::UnicodeWidthStr;

use super::{App, Msg, muted, stem};
use crate::graph::Scope;

// A shared coordinate palette keeps note names out of CSS and lets both
// renderers resize edges and their endpoints together.
const STEPS: u16 = 256;

pub fn stylesheet() -> String {
    let mut css = String::from(include_str!("graph.css"));
    for i in 0..=STEPS {
        let extent = f32::from(i) * 100. / f32::from(STEPS);
        for (class, property) in [('x', "left"), ('y', "top"), ('w', "width"), ('h', "height")] {
            write!(css, ".{class}{i}{{{property}:{extent:.2}%}}").unwrap();
        }
    }
    for i in 0..=12 {
        write!(css, ".d{i}{{--diameter:{}px}}", 6 + i).unwrap();
    }
    css
}

pub fn body(app: &App, scope: Scope) -> [Node<Msg>; 2] {
    let map = app.map(scope);
    let current = app.current_id();
    let near = current.map_or(&[][..], |id| app.graph().neighbors(id));
    let controls = ui::row()
        .key("scope")
        .align("center")
        .gap("sm")
        .child(
            ui::button("Local")
                .key("local")
                .on(scope == Scope::Local)
                .disabled(current.is_none())
                .on_click(Msg::Graph(Scope::Local)),
        )
        .child(
            ui::button("All")
                .key("all")
                .on(scope == Scope::All)
                .on_click(Msg::Graph(Scope::All)),
        )
        .child(muted(
            "count",
            format!("{} notes · {} links", map.nodes.len(), map.edges.len()),
        ));
    // Swap the whole plot on scope changes rather than diffing unrelated edges.
    let key = match scope {
        Scope::Local => "local",
        Scope::All => "all",
    };
    let dense = map.nodes.len() > 120;
    let mut plot = html::div()
        .key(key)
        .class(if dense { "net dense" } else { "net" });
    let grid = |v: f32| (v * f32::from(STEPS)).round() as u16;
    let points: Vec<_> = map.nodes.iter().map(|p| (grid(p.x), grid(p.y))).collect();
    for &(a, b) in &map.edges {
        let (x, y) = points[a];
        let (u, v) = points[b];
        let slope = if (x < u) == (y < v) { "down" } else { "up" };
        let strong = if Some(map.nodes[a].id) == current || Some(map.nodes[b].id) == current {
            " lit"
        } else {
            ""
        };
        plot = plot.child(html::div().class(format!(
            "edge {slope}{strong} x{} y{} w{} h{}",
            x.min(u),
            y.min(v),
            x.abs_diff(u),
            y.abs_diff(v)
        )));
    }
    let mut order: Vec<_> = (0..map.nodes.len()).collect();
    let priority = |id| {
        if Some(id) == current {
            0
        } else if near.binary_search(&id).is_ok() {
            1
        } else {
            2
        }
    };
    order.sort_unstable_by_key(|&i| {
        (
            priority(map.nodes[i].id),
            std::cmp::Reverse(map.nodes[i].degree),
            i,
        )
    });
    let mut labels = Vec::new();
    let width = (app.cols as f64 * app.cell_w - 110.).clamp(120., 920.) as f32;
    let height = (app.rows as f64 * app.cell_h - 220.).max(120.) as f32;
    for i in order {
        let p = &map.nodes[i];
        let (x, y) = points[i];
        let name = stem(&app.vault.notes()[p.id]);
        let d = ((p.degree as f32).sqrt() * 2.).round().min(12.) as u16;
        let tone = match priority(p.id) {
            0 => " focus",
            1 => " near",
            _ => "",
        };
        let mut class = format!("dot{tone} x{x} y{y} d{d}");
        let radius = (name.width() as f32 * 3.8).clamp(14., 65.);
        let cx = (p.x * width).clamp(radius - 38., width - radius + 38.);
        let cy = p.y * height;
        if (!dense || priority(p.id) < 2 || p.degree > 12)
            && labels.iter().all(|&(a, b, r): &(f32, f32, f32)| {
                (a - cx).abs() > r + radius + 10. || (b - cy).abs() > 34.
            })
        {
            labels.push((cx, cy, radius));
            class.push_str(" named");
        }
        if p.x * width < 45. {
            class.push_str(" west");
        }
        if (1. - p.x) * width < 45. {
            class.push_str(" east");
        }
        plot = plot.child(
            html::el("button")
                .key(format!("n{}", p.id))
                .class(class)
                .title(name)
                .on_click(Msg::OpenNode(p.id)),
        );
    }
    [controls.into(), plot.into()]
}
