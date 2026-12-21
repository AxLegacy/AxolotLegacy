// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSView;
use serde::Deserialize;
use tauri::WebviewWindow;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomAnchorRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    viewport_width: f64,
    viewport_height: f64,
}

impl DomAnchorRect {
    fn is_valid(self) -> bool {
        [
            self.x,
            self.y,
            self.width,
            self.height,
            self.viewport_width,
            self.viewport_height,
        ]
        .into_iter()
        .all(f64::is_finite)
            && self.width > 0.0
            && self.height > 0.0
            && self.viewport_width > 0.0
            && self.viewport_height > 0.0
    }
}

/// Keeps the WKWebView aligned to its content superview bounds without mutating
/// private AppKit titlebar container views (which breaks on macOS 26/27).
/// Native traffic-light positioning is handled by Tauri's `trafficLightPosition`.
unsafe fn sync_webview_bounds(
    webview_ptr: *mut std::ffi::c_void,
) -> Result<(), String> {
    assert!(
        MainThreadMarker::new().is_some(),
        "macOS webview AppKit access must run on the main thread"
    );
    let webview = unsafe { Retained::retain(webview_ptr.cast::<NSView>()) }
        .ok_or_else(|| "WKWebView was released".to_string())?;
    let Some(superview) = (unsafe { webview.superview() }) else {
        return Ok(());
    };
    let bounds = superview.bounds();
    if bounds.size.width > 0.0
        && bounds.size.height > 0.0
        && webview.frame() != bounds
    {
        webview.setFrame(bounds);
    }
    Ok(())
}

pub fn install(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|platform_webview| {
        if let Err(error) =
            unsafe { sync_webview_bounds(platform_webview.inner()) }
        {
            tracing::warn!("Failed to align macOS webview bounds: {error}");
        }
    })
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn update_traffic_lights_anchor(
    window: WebviewWindow,
    anchor: DomAnchorRect,
) -> Result<(), String> {
    if !anchor.is_valid() {
        return Err("invalid titlebar anchor geometry".to_string());
    }

    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |platform_webview| {
            let result =
                unsafe { sync_webview_bounds(platform_webview.inner()) };
            let _ = result_tx.send(result);
        })
        .map_err(|error| error.to_string())?;

    result_rx.await.map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_positive_or_non_finite_anchors() {
        let valid = DomAnchorRect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 48.0,
            viewport_width: 1280.0,
            viewport_height: 800.0,
        };
        assert!(valid.is_valid());
        assert!(
            !DomAnchorRect {
                width: 0.0,
                ..valid
            }
            .is_valid()
        );
        assert!(
            !DomAnchorRect {
                height: -1.0,
                ..valid
            }
            .is_valid()
        );
        assert!(
            !DomAnchorRect {
                x: f64::NAN,
                ..valid
            }
            .is_valid()
        );
    }
}
