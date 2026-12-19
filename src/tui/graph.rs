use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::widgets::Widget;
use ratatui::widgets::canvas::{Canvas, Line};
use unicode_width::UnicodeWidthStr;

use super::{ACCENT, Command, Msg, STRONG, Tui};
use crate::graph::{Node, Scope};
use crate::view;

fn point(area: Rect, node: &Node) -> Position {
    let pad = (area.width / 8).min(10);
    let width = area.width.saturating_sub(2 * pad + 1);
    let height = area.height.saturating_sub(2);
    Position::new(
        area.x + pad + (node.x * f32::from(width)).round() as u16,
        area.y + (node.y * f32::from(height)).round() as u16,
    )
}

impl Tui {
    pub(super) fn node_at(&self, scope: Scope, at: Position) -> Command {
        let map = self.app.map(scope);
        map.nodes
            .iter()
            .enumerate()
            .filter(|(_, p)| point(self.panes.note, p) == at)
            .max_by_key(|(i, _)| *i == self.node.at)
            .map_or(Command::Nothing, |(_, p)| {
                Command::Send(Msg::OpenNode(p.id))
            })
    }

    pub(super) fn graph(&self, buf: &mut Buffer, title: Rect, scope: Scope) {
        let map = self.app.map(scope);
        let area = self.panes.note;
        let selected = &map.nodes[self.node.at];
        let notes = self.app.vault.notes();
        let current = self.app.current_id();
        let near = current.map_or(&[][..], |id| self.app.graph().neighbors(id));
        if !title.is_empty() {
            let heading = format!(
                "Graph · {scope:?}   {}   {} notes · {} links",
                notes[selected.id],
                map.nodes.len(),
                map.edges.len()
            );
            buf.set_stringn(title.x, title.y, heading, usize::from(title.width), ACCENT);
        }
        if area.is_empty() {
            return;
        }
        let points: Vec<_> = map.nodes.iter().map(|p| point(area, p)).collect();
        Canvas::default()
            .marker(Marker::Braille)
            .x_bounds([0., f64::from(area.width)])
            .y_bounds([0., f64::from(area.height)])
            .paint(|ctx| {
                let x = |i: usize| f64::from(points[i].x - area.x) + 0.5;
                let y = |i: usize| f64::from(area.bottom() - points[i].y) - 0.5;
                for &(a, b) in &map.edges {
                    let lit = Some(map.nodes[a].id) == current || Some(map.nodes[b].id) == current;
                    ctx.draw(&Line {
                        x1: x(a),
                        x2: x(b),
                        y1: y(a),
                        y2: y(b),
                        color: if lit { Color::Cyan } else { Color::DarkGray },
                    });
                }
            })
            .render(area, buf);
        let mut labels = Vec::new();
        for (i, node) in map.nodes.iter().enumerate() {
            let pos = points[i];
            let style = if Some(node.id) == current {
                STRONG.fg(Color::Yellow)
            } else if near.binary_search(&node.id).is_ok() {
                ACCENT
            } else {
                Style::new().fg(Color::Gray)
            };
            let dot = match node.degree {
                0 => "·",
                1..=2 => "•",
                _ => "●",
            };
            buf[pos].set_symbol(dot).set_style(style);
            if pos.y + 1 >= area.bottom()
                || (map.nodes.len() > 60 && i != self.node.at && Some(node.id) != current)
            {
                continue;
            }
            let label = view::stem(&notes[node.id]);
            let w = label.width().min(22).min(usize::from(area.width)) as u16;
            let left = pos.x.saturating_sub(w / 2).clamp(area.x, area.right() - w);
            let rect = Rect::new(left, pos.y + 1, w, 1);
            if !points.iter().any(|p| rect.contains(*p))
                && !labels.iter().any(|r| rect.intersects(*r))
            {
                buf.set_stringn(left, pos.y + 1, label, usize::from(w), style);
                labels.push(rect);
            }
        }
        buf[points[self.node.at]]
            .set_symbol("◆")
            .set_style(ACCENT.add_modifier(Modifier::REVERSED));
    }
}
