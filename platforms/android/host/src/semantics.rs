//! Serialization of the semantics tree for the Java
//! accessibility bridge.

fn semantics_class_name(role: kairux::widgets::AccessibilityRole) -> &'static str {
    use kairux::widgets::AccessibilityRole::*;
    match role {
        Button => "android.widget.Button",
        Text | Heading => "android.widget.TextView",
        TextField => "android.widget.EditText",
        Checkbox => "android.widget.CheckBox",
        Switch => "android.widget.Switch",
        Slider => "android.widget.SeekBar",
        List => "android.widget.ListView",
        Image => "android.widget.ImageView",
        RadioGroup => "android.widget.RadioGroup",
        Radio => "android.widget.RadioButton",
        ProgressBar => "android.widget.ProgressBar",
        ScrollArea => "android.widget.ScrollView",
        ListItem | Dialog => "android.view.ViewGroup",
        Generic => "android.view.View",
    }
}

/// Encodes the tree for `SemanticsBridge.java`, one line per
/// node, tab-separated: id, parent id (0 = host view), class,
/// label, description, left, top, right, bottom (window px),
/// actions mask, flags, checked (-1 = none), text value,
/// numeric value, min, max, scroll x/y and max scroll x/y (px).
///
/// Merged nodes (already spoken by their control) and nodes
/// blocked by a modal are left out. `origin` is the content
/// rect position inside the window, in physical px.
pub(super) fn encode_semantics(
    nodes: &[kairux::widgets::SemanticsNode],
    density: f32,
    origin: (i32, i32),
) -> String {
    use kairux::widgets::{AccessibilityRole, SemanticsLive, SemanticsValue};
    use std::fmt::Write;
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let px = |v: f32| (v * density).round() as i32;
    let mut out = String::new();
    for node in nodes.iter().filter(|node| !node.blocked && !node.merged) {
        let (x, y, w, h) = node.visible_bounds.unwrap_or(node.bounds);
        let (value_text, value_number) = match &node.value {
            Some(SemanticsValue::Text(text)) => (clean(text), String::new()),
            Some(SemanticsValue::Number(n)) => (String::new(), n.to_string()),
            // Toggles already report `checked`.
            Some(SemanticsValue::Bool(_)) | None => (String::new(), String::new()),
        };
        let flags = [
            node.enabled,
            node.visible_bounds.is_some(),
            node.focused,
            node.role == AccessibilityRole::Heading,
            node.selected == Some(true),
            node.expanded.is_some(),
            node.expanded == Some(true),
            node.live == Some(SemanticsLive::Polite),
            node.live == Some(SemanticsLive::Assertive),
            node.modal,
        ]
        .iter()
        .enumerate()
        .fold(0u32, |mask, (bit, set)| mask | (u32::from(*set) << bit));
        let (min, max) = node
            .range
            .map_or((0.0, 0.0), |range| (range.min, range.max));
        let scroll = node.scroll.map_or([0; 4], |scroll| {
            [
                px(scroll.position.0),
                px(scroll.position.1),
                px(scroll.max_offset.0),
                px(scroll.max_offset.1),
            ]
        });
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            node.id.0,
            node.parent.map_or(0, |parent| parent.0),
            semantics_class_name(node.role),
            clean(node.label.as_deref().unwrap_or_default()),
            clean(node.description.as_deref().unwrap_or_default()),
            px(x) + origin.0,
            px(y) + origin.1,
            px(x + w) + origin.0,
            px(y + h) + origin.1,
            node.actions.0,
            flags,
            node.checked.map_or(-1, i32::from),
            value_text,
            value_number,
            min,
            max,
            scroll[0],
            scroll[1],
            scroll[2],
            scroll[3],
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::encode_semantics;
    use kairux::app::Application;
    use kairux::material::MaterialTheme;
    use kairux::runtime::Runtime;
    use kairux::widgets::{Button, Column, SizedBox, Text, VerticalScroll};
    use kairux::{ButtonId, ScrollId, View};

    struct App;

    impl Application for App {
        fn build(&self, _theme: &MaterialTheme) -> View {
            let content = Column::new()
                .child(Button::new("Save\tall").id(ButtonId(1)))
                .child(SizedBox::new().height(2000))
                .child(Text::new("End"));
            VerticalScroll::new(ScrollId(1)).child(content).build()
        }
    }

    #[test]
    fn lines_carry_hierarchy_window_pixels_and_offscreen_nodes() {
        let config = "width = 200\nheight = 300\nbackend = cpu".parse().unwrap();
        let mut runtime = Runtime::new(config, App).unwrap();
        runtime.set_accessibility_active(true);
        runtime.rebuild().unwrap();
        runtime.render().unwrap();
        let text = encode_semantics(runtime.semantics_tree(), 2.0, (0, 90));
        let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
        assert!(rows.iter().all(|row| row.len() == 20), "{text}");
        let find = |label: &str| rows.iter().find(|row| row[3] == label).unwrap();
        let area = rows
            .iter()
            .find(|row| row[2].ends_with("ScrollView"))
            .unwrap();
        assert_eq!(area[1], "0", "top level");
        assert_eq!(area[5..9], ["0", "90", "400", "690"]);
        let save = find("Save all");
        assert_eq!(save[1], area[0]);
        assert_eq!(save[10], "3", "enabled and visible");
        assert_eq!(find("End")[10], "1", "scrolled out of view");
    }
}
