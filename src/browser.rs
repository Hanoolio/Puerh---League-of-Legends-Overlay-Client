use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use adblock::Engine;
use adblock::request::Request as AdblockRequest;
use eframe::egui;
use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2_22,
};
use webview2_com::{WebResourceRequestedEventHandler, take_pwstr};
use windows::core::{Interface, PWSTR, w};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{PageLoadEvent, Rect as WryRect, WebContext, WebView, WebViewBuilder, WebViewExtWindows};

use crate::adblock_engine;
use crate::settings::puerh_appdata_dir;

const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";

/// Wraps the root window's RawWindowHandle so wry can mount child WebView2 panes inside it.
#[derive(Clone, Copy)]
pub struct ParentWindowHandle(pub RawWindowHandle);

impl HasWindowHandle for ParentWindowHandle {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // Safety: ParentWindowHandle is only held and used while the root eframe window is alive.
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

struct BrowserPane {
    webview: WebView,
    pending_cosmetic_url: Arc<Mutex<Option<String>>>,
    last_bounds: Option<[f32; 4]>,
    last_zoom: Option<f64>,
    current_url: String,
}

impl BrowserPane {
    fn create(
        web_context: &mut WebContext,
        parent: ParentWindowHandle,
        egui_ctx: egui::Context,
        initial_url: &str,
        bounds: egui::Rect,
        zoom: f64,
        engine: &Arc<Engine>,
        blocked_count: &Arc<AtomicUsize>,
    ) -> Result<Self, String> {
        let pending_url = Arc::new(Mutex::new(None));
        let pending_clone = Arc::clone(&pending_url);

        let webview = WebViewBuilder::new_with_web_context(web_context)
            .with_user_agent(DESKTOP_USER_AGENT)
            .with_hotkeys_zoom(true)
            .with_url(initial_url)
            .with_bounds(egui_rect_to_wry(bounds))
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, PageLoadEvent::Finished) {
                    if let Ok(mut slot) = pending_clone.lock() {
                        *slot = Some(url);
                    }
                    egui_ctx.request_repaint();
                }
            })
            .build_as_child(&parent)
            .map_err(|e| format!("Failed to launch Edge WebView2: {e}"))?;

        attach_adblock_filter(&webview, Arc::clone(engine), Arc::clone(blocked_count))?;
        let _ = webview.zoom(zoom);

        Ok(Self {
            webview,
            pending_cosmetic_url: pending_url,
            last_bounds: Some([bounds.min.x, bounds.min.y, bounds.width(), bounds.height()]),
            last_zoom: Some(zoom),
            current_url: initial_url.to_string(),
        })
    }

    fn navigate(&mut self, url: &str) {
        self.current_url = url.to_string();
        let _ = self.webview.load_url(url);
    }

    fn reload(&self) {
        let _ = self.webview.load_url(&self.current_url);
    }

    fn sync_bounds(&mut self, rect: egui::Rect) {
        let next = [rect.min.x, rect.min.y, rect.width(), rect.height()];
        if self.last_bounds == Some(next) {
            return;
        }
        if self.webview.set_bounds(egui_rect_to_wry(rect)).is_ok() {
            self.last_bounds = Some(next);
        }
    }

    fn sync_zoom(&mut self, zoom: f64) {
        if let Some(prev) = self.last_zoom
            && (prev - zoom).abs() < 0.005
        {
            return;
        }
        if self.webview.zoom(zoom).is_ok() {
            self.last_zoom = Some(zoom);
        }
    }

    fn poll_cosmetic_injection(&self, engine: &Engine) {
        let maybe_url = self
            .pending_cosmetic_url
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());

        if let Some(url) = maybe_url
            && let Some(js) = adblock_engine::cosmetic_injection_js(engine, &url)
        {
            let _ = self.webview.evaluate_script(&js);
        }
    }
}

/// Manages one or two (split-screen) kill-switchable Edge WebView2 panes and their adblock engine.
pub struct BrowserManager {
    web_context: Option<WebContext>,
    engine: Option<Arc<Engine>>,
    primary: Option<BrowserPane>,
    secondary: Option<BrowserPane>,
    blocked_count: Arc<AtomicUsize>,
}

impl BrowserManager {
    pub fn new() -> Self {
        Self {
            web_context: None,
            engine: None,
            primary: None,
            secondary: None,
            blocked_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn is_open(&self) -> bool {
        self.primary.is_some()
    }

    pub fn has_engine(&self) -> bool {
        self.engine.is_some()
    }

    pub fn set_engine(&mut self, engine: Arc<Engine>) {
        self.engine = Some(engine);
    }

    pub fn blocked_count(&self) -> usize {
        self.blocked_count.load(Ordering::Relaxed)
    }

    /// Synchronizes open WebView2 panes with the desired single or split-screen layout.
    pub fn sync_layout(
        &mut self,
        parent: ParentWindowHandle,
        egui_ctx: egui::Context,
        left_rect: egui::Rect,
        left_url: &str,
        left_zoom: f64,
        right_pane: Option<(egui::Rect, &str, f64)>,
    ) -> Result<(), String> {
        let Some(engine) = self.engine.as_ref().map(Arc::clone) else {
            return Ok(());
        };

        if self.web_context.is_none() {
            let data_dir = puerh_appdata_dir().join("webview2");
            self.web_context = Some(WebContext::new(Some(data_dir)));
            self.blocked_count.store(0, Ordering::Relaxed);
        }

        let Some(web_context) = self.web_context.as_mut() else {
            return Ok(());
        };

        if let Some(primary) = self.primary.as_mut() {
            primary.sync_bounds(left_rect);
            primary.sync_zoom(left_zoom);
            primary.poll_cosmetic_injection(&engine);
        } else {
            let pane = BrowserPane::create(
                web_context,
                parent,
                egui_ctx.clone(),
                left_url,
                left_rect,
                left_zoom,
                &engine,
                &self.blocked_count,
            )?;
            self.primary = Some(pane);
        }

        match right_pane {
            Some((right_rect, right_url, right_zoom)) => {
                if let Some(secondary) = self.secondary.as_mut() {
                    secondary.sync_bounds(right_rect);
                    secondary.sync_zoom(right_zoom);
                    secondary.poll_cosmetic_injection(&engine);
                } else {
                    let pane = BrowserPane::create(
                        web_context,
                        parent,
                        egui_ctx,
                        right_url,
                        right_rect,
                        right_zoom,
                        &engine,
                        &self.blocked_count,
                    )?;
                    self.secondary = Some(pane);
                }
            }
            None => {
                // Drop the secondary pane immediately when leaving split-screen to free RAM.
                self.secondary = None;
            }
        }

        Ok(())
    }

    /// Completely destroys all WebView2 panes and drops the adblock engine from RAM.
    pub fn close(&mut self) {
        self.secondary = None;
        self.primary = None;
        self.web_context = None;
        self.engine = None;
    }

    pub fn navigate_primary(&mut self, url: &str) {
        if let Some(primary) = self.primary.as_mut() {
            primary.navigate(url);
        }
    }

    pub fn navigate_secondary(&mut self, url: &str) {
        if let Some(secondary) = self.secondary.as_mut() {
            secondary.navigate(url);
        }
    }

    pub fn reload_all(&self) {
        if let Some(primary) = &self.primary {
            primary.reload();
        }
        if let Some(secondary) = &self.secondary {
            secondary.reload();
        }
    }
}

fn egui_rect_to_wry(rect: egui::Rect) -> WryRect {
    WryRect {
        position: LogicalPosition::new(rect.min.x.max(0.0) as f64, rect.min.y.max(0.0) as f64)
            .into(),
        size: LogicalSize::new(rect.width().max(1.0) as f64, rect.height().max(1.0) as f64).into(),
    }
}

/// Hooks into ICoreWebView2::WebResourceRequested to block ad/tracker network requests.
fn attach_adblock_filter(
    webview: &WebView,
    engine: Arc<Engine>,
    blocked_count: Arc<AtomicUsize>,
) -> Result<(), String> {
    let core_webview = webview.webview();
    let env = webview.environment();

    unsafe {
        if let Ok(webview_22) = core_webview.cast::<ICoreWebView2_22>() {
            webview_22
                .AddWebResourceRequestedFilterWithRequestSourceKinds(
                    w!("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )
                .map_err(|e| format!("Failed to register WebResourceRequested filter: {e}"))?;
        } else {
            core_webview
                .AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
                .map_err(|e| format!("Failed to register WebResourceRequested filter: {e}"))?;
        }

        let mut token = 0i64;
        core_webview
            .add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };

                    let request = args.Request()?;
                    let mut uri_ptr = PWSTR::null();
                    request.Uri(&mut uri_ptr)?;
                    let uri = take_pwstr(uri_ptr);

                    let mut method_ptr = PWSTR::null();
                    request.Method(&mut method_ptr)?;
                    let method = take_pwstr(method_ptr).to_ascii_lowercase();

                    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
                    args.ResourceContext(&mut context)?;

                    // Never block top-level document navigations to the page itself.
                    if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                        return Ok(());
                    }

                    let source_url = sender
                        .as_ref()
                        .and_then(|wv| {
                            let mut src = PWSTR::null();
                            wv.Source(&mut src).ok()?;
                            Some(take_pwstr(src))
                        })
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| uri.clone());

                    let req_type = map_resource_context(context);
                    if let Ok(adblock_req) = AdblockRequest::new(&uri, &source_url, req_type, &method)
                    {
                        let result = engine.check_network_request(&adblock_req);
                        if result.should_block() {
                            blocked_count.fetch_add(1, Ordering::Relaxed);
                            let response = env.CreateWebResourceResponse(
                                None,
                                403,
                                w!("Blocked"),
                                w!("Content-Type: text/plain"),
                            )?;
                            args.SetResponse(&response)?;
                        }
                    }

                    Ok(())
                })),
                &mut token,
            )
            .map_err(|e| format!("Failed to attach WebResourceRequested handler: {e}"))?;
    }

    Ok(())
}

fn map_resource_context(
    context: webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_RESOURCE_CONTEXT,
) -> &'static str {
    if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET {
        "stylesheet"
    } else if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE {
        "image"
    } else if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT {
        "script"
    } else if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT {
        "font"
    } else if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST {
        "xmlhttprequest"
    } else if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA {
        "media"
    } else {
        "other"
    }
}