//! Read-only snapshots of the taskbar's XAML tree, for the log.

use windows_core::Interface;

use crate::xaml::{
    self, class_name, children_count, child, IDependencyObject, IFrameworkElement, IUIElement,
    VISIBILITY_VISIBLE,
};

/// One line per element: class, x:Name, size, visibility, opacity.
pub fn describe(element: &IDependencyObject) -> String {
    let mut parts: Vec<String> = Vec::new();

    if let Ok(inspectable) = element.cast::<windows_core::IInspectable>() {
        let class = class_name(&inspectable);
        parts.push(if class.is_empty() { "<unknown>".to_string() } else { class });
    } else {
        parts.push("<unknown>".to_string());
    }

    if let Ok(framework_element) = element.cast::<IFrameworkElement>() {
        let mut raw = std::ptr::null_mut();
        if unsafe { framework_element.Name(&mut raw) }.is_ok() {
            if let Some(name) = xaml::hstring_to_string(raw) {
                if !name.is_empty() {
                    parts.push(format!("#{name}"));
                }
            }
        }
        let (mut width, mut height) = (0.0f64, 0.0f64);
        let width_ok = unsafe { framework_element.ActualWidth(&mut width) }.is_ok();
        let height_ok = unsafe { framework_element.ActualHeight(&mut height) }.is_ok();
        if width_ok && height_ok {
            parts.push(format!("{width:.0}x{height:.0}"));
        }
    }

    if let Ok(ui_element) = element.cast::<IUIElement>() {
        let mut visibility = VISIBILITY_VISIBLE;
        if unsafe { ui_element.Visibility(&mut visibility) }.is_ok() && visibility != VISIBILITY_VISIBLE {
            parts.push(if visibility == xaml::VISIBILITY_COLLAPSED {
                "Collapsed".to_string()
            } else {
                format!("visibility={visibility}")
            });
        }
        let mut opacity = 1.0f64;
        if unsafe { ui_element.Opacity(&mut opacity) }.is_ok() && (opacity - 1.0).abs() > 0.001 {
            parts.push(format!("opacity={opacity:.2}"));
        }
    }

    if let Some(slot) = xaml::layout_slot(element) {
        parts.push(format!("slot=({:.0},{:.0},{:.0},{:.0})", slot.X, slot.Y, slot.Width, slot.Height));
    }

    parts.join(" ")
}

/// Logs a subtree of `root`, limited by `max_depth` and `max_nodes`.
pub fn dump(root: &IDependencyObject, title: &str, max_depth: u32, max_nodes: usize) {
    let mut lines: Vec<String> = Vec::new();
    let mut count = 0usize;
    walk(root, 0, max_depth, max_nodes, &mut lines, &mut count);
    crate::log_info!("probe: {title} ({} nodes)\n{}", count, lines.join("\n"));
}

fn walk(
    element: &IDependencyObject,
    depth: u32,
    max_depth: u32,
    max_nodes: usize,
    lines: &mut Vec<String>,
    count: &mut usize,
) {
    if *count >= max_nodes {
        return;
    }
    *count += 1;
    lines.push(format!("{}{}", "  ".repeat(depth as usize), describe(element)));
    if depth >= max_depth {
        return;
    }
    for index in 0..children_count(element) {
        if let Some(child) = child(element, index) {
            walk(&child, depth + 1, max_depth, max_nodes, lines, count);
        }
    }
}
