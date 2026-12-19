use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use apace_dom::{BaseDocument, DocumentConfig};
use apace_html::{HtmlDocument, HtmlProvider};
use apace_traits::navigation::{NavigationOptions, NavigationProvider};
use apace_traits::net::{AbortController, AbortSignal, Request, Url};
use browser_persistence::{HistoryEntry, HistoryStore, MAX_HISTORY_ENTRIES};
use glory::apace::Renderer;
use glory::prelude::*;
use glory::render::NodeId;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::favicon::{favicon_candidate, probe_favicon_cached};
use crate::history_writer::HistoryWriter;
use crate::navigation::{HOME, History, address_request, allowed};
use crate::{StdNetProvider, pages};

type Page = Rc<RefCell<BaseDocument>>;
type TabId = u64;

pub(crate) enum Command {
    Open(Request),
    Navigate(TabId, Request),
    Submit(String),
    Select(TabId),
    Close(TabId),
    Back,
    Forward,
    Reload,
    Stop,
    Source,
    Screenshot,
    #[cfg(feature = "scene-capture")]
    CaptureScene,
    External,
    ResourceReady,
    HistoryCleared(u64, Result<(), String>),
    Loaded(TabId, u64),
    Favicon {
        tab: TabId,
        generation: u64,
        history_epoch: u64,
        page: Url,
        icon: Url,
    },
}

type LoadResult = Result<(String, String), String>;

// Keep the controller after the main document commits. The document's
// resources and the subsequent favicon probe share this navigation's lifetime.
struct Transfer {
    controller: AbortController,
    task: JoinHandle<()>,
    result: Option<oneshot::Receiver<LoadResult>>,
}

struct Navigation {
    tab: TabId,
    can_clear_history: bool,
    commands: UnboundedSender<Command>,
}

impl NavigationProvider for Navigation {
    fn navigate_to(&self, options: NavigationOptions) {
        let request = options.into_request();
        if request.url.as_str() != "about:clear-history" || self.can_clear_history {
            let _ = self.commands.send(Command::Navigate(self.tab, request));
        }
    }
}

struct Tab {
    id: TabId,
    history: History,
    resolved: Url,
    title: String,
    favicon: Option<String>,
    source: String,
    page: Option<Page>,
    generation: u64,
    transfer: Option<Transfer>,
}

impl Tab {
    fn stop(&mut self) {
        if let Some(transfer) = self.transfer.take() {
            transfer.controller.abort();
            // Apace 0.5 fetch_async does not poll the request signal.
            transfer.task.abort();
        }
        self.generation += 1;
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct TabLabel {
    pub(crate) id: TabId,
    pub(crate) title: String,
    pub(crate) favicon: Option<String>,
    pub(crate) active: bool,
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct Chrome {
    pub(crate) tabs: Vec<TabLabel>,
    pub(crate) back: bool,
    pub(crate) forward: bool,
    pub(crate) loading: bool,
    pub(crate) status: String,
}

pub(crate) struct ChromeView {
    pub(crate) surface: Cage<Option<NodeId>>,
    pub(crate) address: Cage<String>,
    pub(crate) chrome: Cage<Chrome>,
    pub(crate) visits: Cage<Vec<HistoryEntry>>,
}

#[derive(PartialEq)]
enum ClearStatus {
    Idle,
    Pending,
    Failed,
}

struct State {
    tabs: Vec<Tab>,
    current: usize,
    next_id: TabId,
    history: Vec<HistoryEntry>,
    history_writer: HistoryWriter,
    clear: ClearStatus,
}

pub(crate) struct Browser {
    state: RefCell<State>,
    renderer: Renderer,
    surface: Cage<Option<NodeId>>,
    address: Cage<String>,
    chrome: Cage<Chrome>,
    visits: Cage<Vec<HistoryEntry>>,
    commands: UnboundedSender<Command>,
    net: Arc<StdNetProvider>,
}

impl Browser {
    pub(crate) fn new(
        renderer: Renderer,
        view: ChromeView,
        commands: UnboundedSender<Command>,
        net: Arc<StdNetProvider>,
        disk: HistoryStore,
    ) -> Self {
        let ChromeView {
            surface,
            address,
            chrome,
            visits,
        } = view;
        let history = visits.get_untracked();
        Self {
            state: RefCell::new(State {
                tabs: Vec::new(),
                current: 0,
                next_id: 0,
                history,
                history_writer: HistoryWriter::new(disk),
                clear: ClearStatus::Idle,
            }),
            renderer,
            surface,
            address,
            chrome,
            visits,
            commands,
            net,
        }
    }

    pub(crate) fn handle(&self, command: Command) -> Result<(), glory::render::Error> {
        let mut state = self.state.borrow_mut();
        let mut repaint = false;
        let mut update_address = false;
        let mut load = None;
        match command {
            Command::Open(request) => {
                if !allowed(&request.url) {
                    return Ok(());
                }
                let id = state.next_id;
                state.next_id += 1;
                let resolved = request.url.clone();
                state.tabs.push(Tab {
                    id,
                    history: History::new(request),
                    resolved,
                    title: "New Tab".into(),
                    favicon: None,
                    source: String::new(),
                    page: None,
                    generation: 0,
                    transfer: None,
                });
                state.current = state.tabs.len() - 1;
                load = Some(state.current);
                repaint = true;
            }
            Command::Navigate(tab, request) => {
                if !allowed(&request.url) {
                    return Ok(());
                }
                if let Some(index) = state.tabs.iter().position(|item| item.id == tab) {
                    if request.url.as_str() == "about:clear-history" {
                        if state.tabs[index].resolved.as_str() != "about:history" {
                            return Ok(());
                        }
                        if state.clear == ClearStatus::Pending {
                            return Ok(());
                        }
                        state.clear = ClearStatus::Pending;
                        state.history.clear();
                        self.visits.revise(Vec::clear);
                        let receipt = state.history_writer.clear();
                        let epoch = state.history_writer.epoch();
                        let commands = self.commands.clone();
                        tokio::spawn(async move {
                            let result = receipt
                                .await
                                .unwrap_or_else(|_| Err("history writer stopped".into()));
                            let _ = commands.send(Command::HistoryCleared(epoch, result));
                        });
                        for i in 0..state.tabs.len() {
                            if i != index && state.tabs[i].resolved.as_str() == "about:history" {
                                self.load(&mut state, i);
                                repaint |= i == state.current;
                            }
                        }
                    } else {
                        state.tabs[index].history.navigate(request);
                    }
                    load = Some(index);
                }
            }
            Command::HistoryCleared(epoch, result) => {
                if state.history_writer.epoch() != epoch || state.clear != ClearStatus::Pending {
                    return Ok(());
                }
                state.clear = match result {
                    Ok(()) => ClearStatus::Idle,
                    Err(error) => {
                        eprintln!("Could not clear history: {error}");
                        ClearStatus::Failed
                    }
                };
            }
            Command::Submit(address) => {
                let Some(request) = address_request(&address) else {
                    return Ok(());
                };
                let current = state.current;
                state.tabs[current].history.navigate(request);
                load = Some(current);
            }
            Command::Select(tab) => {
                if let Some(index) = state.tabs.iter().position(|item| item.id == tab) {
                    state.current = index;
                    repaint = true;
                    update_address = true;
                }
            }
            Command::Close(tab) => {
                if let Some(index) = state.tabs.iter().position(|item| item.id == tab) {
                    state.tabs.remove(index);
                    if state.tabs.is_empty() {
                        drop(state);
                        return self.handle(Command::Open(Request::get(Url::parse(HOME).unwrap())));
                    }
                    if index < state.current {
                        state.current -= 1;
                    } else if index == state.current {
                        state.current = index.min(state.tabs.len() - 1);
                        update_address = true;
                        repaint = true;
                    }
                }
            }
            Command::Back | Command::Forward | Command::Reload => {
                let current = state.current;
                let tab = &mut state.tabs[current];
                let refresh = match command {
                    Command::Back => tab.history.back(),
                    Command::Forward => tab.history.forward(),
                    _ => true,
                };
                if refresh {
                    load = Some(current);
                }
            }
            Command::Stop => {
                let current = state.current;
                state.tabs[current].stop();
            }
            Command::External => {
                let url = &state.tabs[state.current].resolved;
                if matches!(url.scheme(), "http" | "https") {
                    let url = url.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Err(error) = webbrowser::open(url.as_str()) {
                            eprintln!("Could not open {url}: {error}");
                        }
                    });
                }
            }
            Command::Source => {
                let tab = &state.tabs[state.current];
                let source = pages::source(&tab.source);
                let url = Url::parse("about:source").unwrap();
                drop(state);
                self.handle(Command::Open(Request::get(url.clone())))?;
                let mut state = self.state.borrow_mut();
                let index = state.current;
                let id = state.tabs[index].id;
                state.tabs[index].page = Some(self.parse(id, &url, &source, None));
                state.tabs[index].title = "Page source".into();
                self.publish(&state, true, true)?;
                return Ok(());
            }
            Command::Screenshot => {
                drop(state);
                self.screenshot()?;
                return Ok(());
            }
            #[cfg(feature = "scene-capture")]
            Command::CaptureScene => {
                drop(state);
                if let Some(surface) = self.surface.get_untracked() {
                    crate::capture::save_page_scene(&self.renderer, surface)?;
                }
                return Ok(());
            }
            Command::ResourceReady => {
                self.renderer.invalidate();
                return Ok(());
            }
            Command::Loaded(id, generation) => {
                let Some(index) = state
                    .tabs
                    .iter()
                    .position(|tab| tab.id == id && tab.generation == generation)
                else {
                    return Ok(());
                };
                let history_epoch = state.history_writer.epoch();
                let tab = &mut state.tabs[index];
                let Some(transfer) = &mut tab.transfer else {
                    return Ok(());
                };
                let Some(result) = transfer.result.as_mut().and_then(|rx| rx.try_recv().ok())
                else {
                    return Ok(());
                };
                transfer.result = None;
                let (resolved, html, success) = match result {
                    Ok((resolved, html)) => {
                        let url = Url::parse(&resolved).unwrap_or_else(|_| tab.resolved.clone());
                        if html.is_empty() {
                            (url, include_str!("../assets/404.html").to_owned(), false)
                        } else {
                            (url, html, true)
                        }
                    }
                    Err(error) => (
                        tab.resolved.clone(),
                        include_str!("../assets/error.html").replace(
                            "<p id=\"error\">error</p>",
                            &format!("<p id=\"error\">{}</p>", glory::html::escape(&error)),
                        ),
                        false,
                    ),
                };
                let signal = transfer.controller.signal.clone();
                let page = self.parse(id, &resolved, &html, Some(signal.clone()));
                let document = page.borrow();
                let title = document
                    .find_title_node()
                    .map(|node| node.text_content())
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| resolved.to_string());
                let candidate = success
                    .then(|| {
                        favicon_candidate(resolved.as_str(), document.favicon_url().as_deref())
                    })
                    .flatten()
                    .filter(|url| matches!(url.scheme(), "http" | "https"));
                drop(document);
                tab.resolved = resolved.clone();
                tab.source = html;
                tab.title = title.clone();
                tab.page = Some(page);
                if let Some(candidate) = candidate {
                    let commands = self.commands.clone();
                    let net = self.net.clone();
                    let page = resolved.clone();
                    transfer.task = tokio::spawn(async move {
                        if let Some(icon) = probe_favicon_cached(candidate, signal, &net).await {
                            let _ = commands.send(Command::Favicon {
                                tab: id,
                                generation,
                                history_epoch,
                                page,
                                icon,
                            });
                        }
                    });
                }
                if success {
                    let entry = HistoryEntry::new(resolved.clone(), title, None);
                    if state
                        .history
                        .first()
                        .is_some_and(|previous| previous.url == resolved)
                    {
                        state.history[0] = entry.clone();
                    } else {
                        state.history.insert(0, entry.clone());
                        state.history.truncate(MAX_HISTORY_ENTRIES);
                    }
                    self.visits.revise(|items| items.clone_from(&state.history));
                    state.history_writer.record(entry);
                }
                repaint = index == state.current;
                update_address = repaint;
            }
            Command::Favicon {
                tab: id,
                generation,
                history_epoch,
                page,
                icon,
            } => {
                if let Some(tab) = state
                    .tabs
                    .iter_mut()
                    .find(|item| item.id == id && item.generation == generation)
                {
                    tab.favicon = Some(icon.to_string());
                }
                state.history_writer.favicon(history_epoch, page, icon);
            }
        }
        if let Some(index) = load {
            self.load(&mut state, index);
            repaint |= index == state.current;
            update_address |= index == state.current;
        }
        self.publish(&state, repaint, update_address)
    }

    fn load(&self, state: &mut State, index: usize) {
        let tab = &mut state.tabs[index];
        tab.stop();
        tab.favicon = None;
        let generation = tab.generation;
        let mut request = tab.history.request().clone();
        tab.resolved = request.url.clone();
        if let Some((html, title)) = pages::about(&request.url, &state.history) {
            tab.page = Some(self.parse(tab.id, &request.url, &html, None));
            tab.source = html;
            tab.title = title.into();
            return;
        }
        let controller = AbortController::default();
        request = request.signal(controller.signal.clone());
        // Queued commands contain only identity. Replacing or closing a tab
        // drops its receiver and any buffered HTML, even before the UI drains.
        let (body, result) = oneshot::channel();
        let id = tab.id;
        let net = self.net.clone();
        let commands = self.commands.clone();
        let task = tokio::spawn(async move {
            let result = net
                .fetch_async(request)
                .await
                .map(|(url, bytes)| (url, String::from_utf8_lossy(&bytes).into_owned()))
                .map_err(|error| format!("{error:?}"));
            if body.send(result).is_ok() {
                let _ = commands.send(Command::Loaded(id, generation));
            }
        });
        tab.transfer = Some(Transfer {
            controller,
            task,
            result: Some(result),
        });
    }

    fn parse(&self, tab: TabId, url: &Url, html: &str, abort_signal: Option<AbortSignal>) -> Page {
        let config = DocumentConfig {
            base_url: Some(url.to_string()),
            net_provider: Some(self.net.clone()),
            navigation_provider: Some(Arc::new(Navigation {
                tab,
                can_clear_history: url.as_str() == "about:history",
                commands: self.commands.clone(),
            })),
            html_parser_provider: Some(Arc::new(HtmlProvider)),
            abort_signal,
            ..Default::default()
        };
        Rc::new(RefCell::new(
            HtmlDocument::from_html(html, config).into_inner(),
        ))
    }

    fn screenshot(&self) -> Result<(), glory::render::Error> {
        let Some(surface) = self.surface.get_untracked() else {
            return Ok(());
        };
        let node = self.renderer.engine_id(surface, glory::html::Part::Main)?;
        let Some(rect) = self
            .renderer
            .inspect(|doc| doc.get_client_bounding_rect(node))
        else {
            return Ok(());
        };
        let mut raster = glory::apace::Raster::new();
        raster
            .draw(&self.renderer)
            .map_err(|error| glory::render::Error::Backend(error.to_string()))?;
        let Some(frame) = raster.frame() else {
            return Ok(());
        };
        let scale = f64::from(frame.scale);
        let x = (rect.x * scale).floor().max(0.) as u32;
        let y = (rect.y * scale).floor().max(0.) as u32;
        let right = ((rect.x + rect.width) * scale)
            .ceil()
            .min(f64::from(frame.width)) as u32;
        let bottom = ((rect.y + rect.height) * scale)
            .ceil()
            .min(f64::from(frame.height)) as u32;
        if right <= x || bottom <= y {
            return Ok(());
        }
        let buffer =
            image::RgbaImage::from_raw(frame.width, frame.height, raster.pixels().to_vec())
                .ok_or_else(|| glory::render::Error::Backend("invalid screenshot frame".into()))?;
        let image = image::imageops::crop_imm(&buffer, x, y, right - x, bottom - y).to_image();
        tokio::task::spawn_blocking(move || {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("PNG image", &["png"])
                .set_file_name("page.png")
                .save_file()
                && let Err(error) = image.save_with_format(path, image::ImageFormat::Png)
            {
                eprintln!("Could not save page screenshot: {error}");
            }
        });
        Ok(())
    }

    fn publish(
        &self,
        state: &State,
        repaint: bool,
        address: bool,
    ) -> Result<(), glory::render::Error> {
        let tab = &state.tabs[state.current];
        if address {
            self.address
                .revise(|value| *value = tab.resolved.to_string());
        }
        if repaint && let Some(surface) = self.surface.get_untracked() {
            let document = tab
                .page
                .clone()
                .map(|page| Box::new(page) as Box<dyn apace_dom::Document>);
            self.renderer.set_subdocument(surface, document)?;
        }
        let chrome = Chrome {
            tabs: state
                .tabs
                .iter()
                .map(|item| TabLabel {
                    id: item.id,
                    title: item.title.clone(),
                    favicon: item.favicon.clone(),
                    active: item.id == tab.id,
                })
                .collect(),
            back: tab.history.has_back(),
            forward: tab.history.has_forward(),
            loading: tab
                .transfer
                .as_ref()
                .is_some_and(|transfer| transfer.result.is_some()),
            status: match state.clear {
                ClearStatus::Idle => tab.resolved.to_string(),
                ClearStatus::Pending => "Clearing history…".into(),
                ClearStatus::Failed => {
                    "Could not clear saved history. Open History and retry Clear history.".into()
                }
            },
        };
        if self.chrome.get_untracked() != chrome {
            self.chrome.revise(|value| *value = chrome);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_survives_selection_and_commit_but_not_reload_stop_or_close() {
        // Keep Tokio's network tasks parked. Supply completions in the order
        // a busy UI would see them, including one from a superseded request.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let app = glory::apace::shell::WindowApp::new();
        let renderer = app.renderer().clone();
        app.mount(widget(move |scope| {
            let (commands, _events) = tokio::sync::mpsc::unbounded_channel();
            let browser = Browser::new(
                renderer.clone(),
                ChromeView {
                    surface: scope.cage(None),
                    address: scope.cage(String::new()),
                    chrome: scope.cage(Chrome::default()),
                    visits: scope.cage(Vec::new()),
                },
                commands,
                Arc::new(StdNetProvider::new(None)),
                HistoryStore::in_memory().unwrap(),
            );
            let signal = || {
                let state = browser.state.borrow();
                let tab = &state.tabs[0];
                (
                    tab.generation,
                    tab.transfer.as_ref().unwrap().controller.signal.clone(),
                )
            };

            let page = "https://example.org/";
            browser
                .handle(Command::Open(address_request(page).unwrap()))
                .unwrap();
            let epoch = browser.state.borrow().history_writer.epoch();
            browser.state.borrow_mut().clear = ClearStatus::Pending;
            browser
                .handle(Command::HistoryCleared(epoch.wrapping_add(1), Ok(())))
                .unwrap();
            assert!(browser.state.borrow().clear == ClearStatus::Pending);
            browser
                .handle(Command::HistoryCleared(
                    epoch,
                    Err("test write failure".into()),
                ))
                .unwrap();
            assert!(browser.state.borrow().clear == ClearStatus::Failed);
            browser
                .handle(Command::HistoryCleared(epoch, Ok(())))
                .unwrap();
            assert!(browser.state.borrow().clear == ClearStatus::Failed);
            browser.state.borrow_mut().clear = ClearStatus::Pending;
            browser
                .handle(Command::HistoryCleared(epoch, Ok(())))
                .unwrap();
            assert!(browser.state.borrow().clear == ClearStatus::Idle);

            let (first, old) = signal();
            let (tx, rx) = oneshot::channel();
            browser.state.borrow_mut().tabs[0]
                .transfer
                .as_mut()
                .unwrap()
                .result = Some(rx);
            browser.handle(Command::Reload).unwrap();
            assert!(old.aborted());
            assert!(tx.is_closed());
            let (next, current) = signal();
            browser.handle(Command::Loaded(0, first)).unwrap();
            assert!(browser.chrome.get_untracked().loading);
            browser
                .handle(Command::Open(address_request(HOME).unwrap()))
                .unwrap();
            browser.handle(Command::Select(0)).unwrap();
            assert!(!current.aborted());

            let (tx, rx) = oneshot::channel();
            tx.send(Ok((page.into(), "<title>Current</title>".into())))
                .unwrap();
            {
                let mut state = browser.state.borrow_mut();
                let transfer = state.tabs[0].transfer.as_mut().unwrap();
                transfer.task.abort();
                transfer.result = Some(rx);
            }
            browser.handle(Command::Loaded(0, next)).unwrap();
            assert!(!browser.chrome.get_untracked().loading);
            assert!(!current.aborted());
            browser.handle(Command::Reload).unwrap();
            assert!(current.aborted());
            let (_, stopped) = signal();
            browser.handle(Command::Stop).unwrap();
            assert!(stopped.aborted());
            browser.handle(Command::Reload).unwrap();
            let (_, closed) = signal();
            browser.handle(Command::Close(0)).unwrap();
            assert!(closed.aborted());
            Ok(())
        }))
        .unwrap();
    }
}
