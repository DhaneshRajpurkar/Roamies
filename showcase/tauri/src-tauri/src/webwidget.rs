// Web widgets: a live web page in a small always-on-top window, like a widget on the desktop ("pin the weather as a
// widget"). The sidecar owns the list (settings: webWidgets) and asks for each one with
// { type: "web_widget", action: "open" | "close", id, url, title, x, y, w, h }; this opens, moves or closes the window
// and tells it back when the user moves, resizes or closes one ({ type: "web_widget_event", id, ... }).
//
// The page is someone else's site: it gets no Tauri commands. Tauri refuses every custom command from a remote
// origin unless a capability with a `remote` context allows it, and Roamies has none (see tauri webview/mod.rs,
// "remote_origin_blocked_for_custom_commands_without_app_manifest"). The sidecar also checks the link first
// (safety.mjs checkWidget: http and https only, no passwords, no *.localhost, which Tauri treats as its own pages).

use serde_json::{json, Value};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindowBuilder};

const PREFIX: &str = "webw-";
const DEFAULT_W: f64 = 380.0;
const DEFAULT_H: f64 = 300.0;

/// The window label for a widget id: letters, digits and dashes only (Tauri labels are restricted), at most 40.
pub fn label_for(id: &str) -> Option<String> {
    let clean: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
    if clean.is_empty() {
        None
    } else {
        Some(format!("{PREFIX}{clean}"))
    }
}

fn num(msg: &Value, k: &str) -> Option<f64> {
    msg.get(k).and_then(Value::as_f64).filter(|v| v.is_finite())
}

/// A size kept on screen-friendly terms: 200 to 1600 wide, 150 to 1200 tall.
pub fn clamp_size(w: Option<f64>, h: Option<f64>) -> (f64, f64) {
    (w.unwrap_or(DEFAULT_W).clamp(200.0, 1600.0), h.unwrap_or(DEFAULT_H).clamp(150.0, 1200.0))
}

pub fn handle(app: &AppHandle, msg: &Value, to_sidecar: fn(&AppHandle, &Value)) {
    let Some(label) = msg.get("id").and_then(Value::as_str).and_then(label_for) else { return };
    let id = label[PREFIX.len()..].to_string();
    match msg.get("action").and_then(Value::as_str) {
        Some("close") => {
            if let Some(w) = app.get_webview_window(&label) {
                let _ = w.destroy();
            }
        }
        Some("open") => {
            let Some(url) = msg.get("url").and_then(Value::as_str).and_then(|u| u.parse::<tauri::Url>().ok()) else { return };
            if !matches!(url.scheme(), "http" | "https") {
                return;
            }
            let title = msg.get("title").and_then(Value::as_str).unwrap_or("Widget").chars().take(60).collect::<String>();
            let (w, h) = clamp_size(num(msg, "w"), num(msg, "h"));
            if let Some(win) = app.get_webview_window(&label) {
                // Already open: go to the new page and come to the front.
                let _ = win.navigate(url);
                let _ = win.set_title(&title);
                if msg.get("w").is_some() || msg.get("h").is_some() {
                    let _ = win.set_size(LogicalSize::new(w, h));
                }
                let _ = win.show();
                let _ = win.set_focus();
                return;
            }
            let mut b = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
                .title(&title)
                .inner_size(w, h)
                .min_inner_size(200.0, 150.0)
                .resizable(true)
                .maximizable(false)
                .minimizable(true)
                .always_on_top(true)
                .skip_taskbar(true)
                .focused(false);
            let corner = msg.get("corner").and_then(Value::as_str);
            match (num(msg, "x"), num(msg, "y"), corner.and_then(|c| corner_spot(app, c, w, h))) {
                (Some(x), Some(y), None) => b = b.position(x, y),
                (_, _, Some((x, y))) => b = b.position(x, y),
                _ => b = b.center(),
            }
            match b.build() {
                Ok(win) => {
                    let app2 = app.clone();
                    let win2 = win.clone();
                    win.on_window_event(move |e| match e {
                        tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                            let scale = win2.scale_factor().unwrap_or(1.0);
                            let (Ok(p), Ok(s)) = (win2.outer_position(), win2.inner_size()) else { return };
                            let p: LogicalPosition<f64> = p.to_logical(scale);
                            let s: LogicalSize<f64> = s.to_logical(scale);
                            to_sidecar(&app2, &json!({ "type": "web_widget_event", "id": id, "event": "moved", "x": p.x.round(), "y": p.y.round(), "w": s.width.round(), "h": s.height.round() }));
                        }
                        // Closed by the user (its ×), not by Roamies quitting: then it's gone for good.
                        tauri::WindowEvent::CloseRequested { .. } => {
                            to_sidecar(&app2, &json!({ "type": "web_widget_event", "id": id, "event": "closed" }));
                        }
                        _ => {}
                    });
                }
                Err(e) => eprintln!("web widget failed to open: {e}"),
            }
        }
        _ => {}
    }
}

/// Where a widget of this size sits in a corner of the main screen's work area (clear of the taskbar), in points.
fn corner_spot(app: &AppHandle, corner: &str, w: f64, h: f64) -> Option<(f64, f64)> {
    let m = app.primary_monitor().ok()??;
    let scale = m.scale_factor();
    let area = m.work_area();
    let pos: LogicalPosition<f64> = area.position.to_logical(scale);
    let size: LogicalSize<f64> = area.size.to_logical(scale);
    Some(place(corner, (pos.x, pos.y, size.width, size.height), w, h))
}

/// A corner of the area (x, y, width, height) for a window w by h, 16 points in from the edges (the middle otherwise).
pub fn place(corner: &str, (ax, ay, aw, ah): (f64, f64, f64, f64), w: f64, h: f64) -> (f64, f64) {
    const GAP: f64 = 16.0;
    let (left, top) = (ax + GAP, ay + GAP);
    let (right, bottom) = (ax + aw - w - GAP, ay + ah - h - GAP - 32.0); // 32: the title bar sits above the page
    match corner {
        "top-left" => (left, top),
        "top-right" => (right, top),
        "bottom-left" => (left, bottom),
        "bottom-right" => (right, bottom),
        _ => (ax + (aw - w) / 2.0, ay + (ah - h) / 2.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_safe() {
        assert_eq!(label_for("weather-1").as_deref(), Some("webw-weather-1"));
        assert_eq!(label_for("a b/c..d").as_deref(), Some("webw-abcd"));
        assert_eq!(label_for("../"), None);
        assert_eq!(label_for(""), None);
    }

    #[test]
    fn corners_sit_inside_the_area() {
        let area = (0.0, 0.0, 1920.0, 1040.0);
        assert_eq!(place("top-left", area, 380.0, 300.0), (16.0, 16.0));
        assert_eq!(place("top-right", area, 380.0, 300.0), (1524.0, 16.0));
        assert_eq!(place("bottom-right", area, 380.0, 300.0), (1524.0, 692.0));
        assert_eq!(place("middle", area, 380.0, 300.0), (770.0, 370.0));
    }

    #[test]
    fn sizes_stay_sensible() {
        assert_eq!(clamp_size(None, None), (DEFAULT_W, DEFAULT_H));
        assert_eq!(clamp_size(Some(10.0), Some(99999.0)), (200.0, 1200.0));
    }
}
