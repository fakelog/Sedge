//! Structural assertions against GPUI Fast's real painted AccessKit update.
//! The platform is a test window; no host accessibility service is involved.
use gpui_kit::{App, Window, test::TestWindowExt as _};
use serde_json::{Map, Value};

pub(super) struct PaintedTree(Value);

impl PaintedTree {
    pub(super) fn capture(w: &mut Window, cx: &mut App) -> Self {
        w.render_frame(cx);
        assert!(w.is_a11y_active(), "accessibility must actually be active");
        let tree: Value = serde_json::from_str(
            &w.debug_a11y_tree_json()
                .expect("GPUI published a real AccessKit update"),
        )
        .unwrap();
        assert!(tree["frame"]["node_count"].as_u64().is_some_and(|n| n > 0));
        Self(tree)
    }

    fn nodes(&self) -> &Map<String, Value> {
        self.0["nodes"].as_object().expect("AccessKit nodes")
    }

    pub(super) fn node(&self, id: &str) -> &Value {
        &self.nodes()[id]
    }

    pub(super) fn named(&self, role: &str, label: &str) -> &str {
        let mut found = self.nodes().iter().filter_map(|(id, node)| {
            (node["aria"]["role"] == role && node["aria"]["label"] == label).then_some(id.as_str())
        });
        let id = found
            .next()
            .unwrap_or_else(|| panic!("Missing {role} {label}: {}", self.0));
        assert!(found.next().is_none(), "Duplicate {role} {label}");
        id
    }

    pub(super) fn lacks_name(&self, role: &str, label: &str) -> bool {
        !self
            .nodes()
            .values()
            .any(|node| node["aria"]["role"] == role && node["aria"]["label"] == label)
    }

    pub(super) fn focused(&self, role: &str, label: &str) {
        assert_eq!(
            self.0["gpui_focus"].as_str(),
            Some(self.named(role, label)),
            "Actual AccessKit focus did not follow native keyboard focus"
        );
    }

    pub(super) fn has_action(&self, id: &str, action: &str) {
        assert!(
            self.node(id)["aria"]["on_action"]
                .as_array()
                .is_some_and(|actions| actions.iter().any(|a| a == action)),
            "Missing {action} on {}",
            self.node(id)
        );
    }

    pub(super) fn label_values(&self, text: &str) -> usize {
        self.nodes()
            .values()
            .filter(|node| node["aria"]["role"] == "Label" && node["aria"]["value"] == text)
            .count()
    }

    pub(super) fn lacks_text(&self, text: &str) -> bool {
        !self.0.to_string().contains(text)
    }

    pub(super) fn descendants<'a>(&'a self, id: &str) -> Vec<&'a str> {
        fn visit<'a>(tree: &'a PaintedTree, id: &str, result: &mut Vec<&'a str>) {
            if let Some(children) = tree.node(id)["children"].as_array() {
                for child in children {
                    let child = child.as_str().expect("AccessKit child id");
                    assert!(!result.contains(&child), "duplicate/cyclic tree child");
                    result.push(child);
                    visit(tree, child, result);
                }
            }
        }
        let mut result = Vec::new();
        visit(self, id, &mut result);
        result
    }

    pub(super) fn list_items(&self, region: &str) -> Vec<&str> {
        let region = self.named("Region", region);
        let list = self.named("List", "Loaded messages");
        assert!(self.descendants(region).contains(&list));
        self.descendants(list)
            .into_iter()
            .filter(|id| self.node(id)["aria"]["role"] == "ListItem")
            .collect()
    }

    pub(super) fn item_contains_label(&self, item: &str, text: &str) -> bool {
        self.descendants(item).into_iter().any(|id| {
            let node = self.node(id);
            node["aria"]["role"] == "Label" && node["aria"]["value"] == text
        })
    }
}
