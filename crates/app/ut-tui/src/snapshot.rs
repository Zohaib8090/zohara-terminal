//! Saving which tabs, splits and folders are open, and opening them again
//! ("Restore previous tabs", "Workspaces").
//!
//! Only the arrangement is saved: shells start fresh in the same folders.
//! What was on screen isn't written anywhere, since it can hold secrets.

use serde_json::{json, Value};
use ut_ui::{Direction, Layout};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TabSnapshot {
    pub name: Option<String>,
    pub color: Option<u8>,
    pub panes: Vec<PaneSnapshot>,
    /// Splits by position in `panes` instead of pane number.
    pub layout: Option<Layout>,
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PaneSnapshot {
    pub folder: Option<String>,
    /// Typed into the new shell and run through the usual check.
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    pub tabs: Vec<TabSnapshot>,
    pub active: usize,
}

fn layout_to_json(l: &Layout) -> Value {
    match l {
        Layout::Leaf(i) => json!(i),
        Layout::Split { direction, children } => json!({
            "split": if *direction == Direction::Horizontal { "columns" } else { "rows" },
            "parts": children.iter().map(|(c, r)| json!([layout_to_json(c), r])).collect::<Vec<_>>(),
        }),
    }
}

fn layout_from_json(v: &Value, depth: u8) -> Option<Layout> {
    if let Some(i) = v.as_u64() {
        return Some(Layout::Leaf(i));
    }
    if depth > 16 {
        return None;
    }
    let direction = if v["split"] == "columns" { Direction::Horizontal } else { Direction::Vertical };
    let children: Vec<(Layout, f32)> =
        v["parts"].as_array()?.iter().map(|p| Some((layout_from_json(&p[0], depth + 1)?, (p[1].as_f64()? as f32).clamp(0.01, 1.0)))).collect::<Option<_>>()?;
    if children.len() < 2 {
        return None;
    }
    let total: f32 = children.iter().map(|(_, r)| r).sum();
    Some(Layout::Split { direction, children: children.into_iter().map(|(c, r)| (c, r / total)).collect() })
}

impl Snapshot {
    pub fn to_json(&self) -> String {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "color": t.color,
                    "active": t.active,
                    "layout": t.layout.as_ref().map(layout_to_json),
                    "panes": t.panes.iter().map(|p| json!({"folder": p.folder, "command": p.command})).collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::to_string_pretty(&json!({"version": 1, "active": self.active, "tabs": tabs})).unwrap_or_default()
    }

    /// Read a saved arrangement. Anything that doesn't fit together (a
    /// split naming a pane that isn't there) falls back to plain panes.
    pub fn from_json(text: &str) -> Option<Snapshot> {
        let v: Value = serde_json::from_str(text).ok()?;
        let string = |v: &Value| v.as_str().map(str::to_string);
        let tabs = v["tabs"]
            .as_array()?
            .iter()
            .take(100)
            .filter_map(|t| {
                let panes: Vec<PaneSnapshot> =
                    t["panes"].as_array()?.iter().take(40).map(|p| PaneSnapshot { folder: string(&p["folder"]), command: string(&p["command"]) }).collect();
                if panes.is_empty() {
                    return None;
                }
                let layout = layout_from_json(&t["layout"], 0).filter(|l| {
                    let mut ids = l.leaves();
                    ids.sort_unstable();
                    ids == (0..panes.len() as u64).collect::<Vec<_>>()
                });
                Some(TabSnapshot {
                    name: string(&t["name"]),
                    color: t["color"].as_u64().map(|c| (c % 16) as u8),
                    active: (t["active"].as_u64().unwrap_or(0) as usize).min(panes.len() - 1),
                    panes,
                    layout,
                })
            })
            .collect::<Vec<_>>();
        let active = (v["active"].as_u64().unwrap_or(0) as usize).min(tabs.len().saturating_sub(1));
        Some(Snapshot { tabs, active })
    }
}

/// Swap the leaves of a layout for others, keeping its shape.
pub fn renumber(l: &Layout, to: &dyn Fn(u64) -> u64) -> Layout {
    match l {
        Layout::Leaf(i) => Layout::Leaf(to(*i)),
        Layout::Split { direction, children } => {
            Layout::Split { direction: *direction, children: children.iter().map(|(c, r)| (renumber(c, to), *r)).collect() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arrangement_survives_saving() {
        let mut layout = Layout::leaf(0);
        layout.split(0, 1, Direction::Horizontal);
        layout.split(1, 2, Direction::Vertical);
        let pane = |f: &str| PaneSnapshot { folder: Some(f.into()), command: None };
        let s = Snapshot {
            active: 1,
            tabs: vec![
                TabSnapshot { panes: vec![pane("/tmp")], ..Default::default() },
                TabSnapshot { name: Some("web".into()), color: Some(4), panes: vec![pane("/a"), pane("/b"), pane("/c")], layout: Some(layout), active: 2 },
            ],
        };
        assert_eq!(Snapshot::from_json(&s.to_json()), Some(s));
    }

    #[test]
    fn a_damaged_file_does_no_harm() {
        assert_eq!(Snapshot::from_json("{"), None);
        assert_eq!(Snapshot::from_json("{\"tabs\":[{\"panes\":[]}]}").unwrap().tabs.len(), 0);
        let odd = r#"{"active":9,"tabs":[{"active":5,"panes":[{"folder":"/x"}],"layout":{"split":"rows","parts":[[0,0.5],[7,0.5]]}}]}"#;
        let s = Snapshot::from_json(odd).unwrap();
        assert_eq!((s.active, s.tabs[0].active, s.tabs[0].layout.is_none()), (0, 0, true));
    }
}
