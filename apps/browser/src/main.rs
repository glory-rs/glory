use std::rc::Rc;
use std::sync::Arc;

use apace_traits::net::Request;
use glory::apace::Config;
use glory::apace::shell::{Shell, WindowApp, WindowAttributes};
use glory::prelude::*;
use glory::render::Event;
use glory::ui::events::{activate, commit, value_changed};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

mod browser;
#[cfg(feature = "scene-capture")]
mod capture;
mod favicon;
mod history_writer;
mod navigation;
mod pages;

use browser::{Browser, Chrome, ChromeView, Command};
use browser_persistence::{HistoryStore, MAX_HISTORY_ENTRIES};
use navigation::{HOME, address_request};

type StdNetProvider = apace_net::Provider;

fn button_command(
    label: impl Into<Vary<String>>,
    sender: UnboundedSender<Command>,
    command: impl Fn() -> Command + 'static,
) -> glory::ui::Button {
    button().label(label).on(activate, move |_| {
        let _ = sender.send(command());
    })
}

fn browser_window(
    initial: Request,
    disk: HistoryStore,
) -> glory::ui::Result<(WindowApp, UnboundedSender<Command>)> {
    let (commands, events) = unbounded_channel();
    let wake = commands.clone();
    let net = Arc::new(StdNetProvider::new(Some(Arc::new(move |_| {
        let _ = wake.send(Command::ResourceReady);
    }))));
    let app = WindowApp::with_config(Config {
        provider: Some(net.clone()),
        ..Config::default()
    });
    app.renderer()
        .set_css(include_str!("../assets/browser.css"));
    let renderer = app.renderer().clone();
    let ui_commands = commands.clone();
    let visits = disk.load_recent(MAX_HISTORY_ENTRIES);
    let mut startup = Some((renderer, net, disk, visits, events));
    app.mount(widget(move |scope| {
        let (renderer, net, disk, visits, mut events) =
            startup.take().ok_or(glory::ui::Error::Gone)?;
        let surface = scope.cage(None);
        let input_node = scope.cage(None);
        let address = scope.cage(String::new());
        let draft = scope.cage(String::new());
        let chrome = scope.cage(Chrome::default());
        let visits = scope.cage(visits);
        let browser = Rc::new(Browser::new(
            renderer,
            ChromeView {
                surface,
                address,
                chrome,
                visits,
            },
            ui_commands.clone(),
            net,
            disk,
        ));
        let weak = scope.downgrade();
        scope.spawn_background(async move {
            while let Some(command) = events.recv().await {
                if let Err(error) = browser.handle(command)
                    && let Some(scope) = weak.upgrade()
                {
                    scope.report_error(error);
                }
            }
        })?;

        let weak = scope.downgrade();
        scope.effect(move || {
            let value = address.get();
            if let Some(node) = input_node.get()
                && let Some(scope) = weak.upgrade()
                && let Err(error) = scope.set_input_value(node, value)
            {
                scope.report_error(error);
            }
        });
        let tabs = chrome.map(|state| state.tabs.clone());
        let back = chrome.map(|state| state.back);
        let forward = chrome.map(|state| state.forward);
        let loading = chrome.map(|state| state.loading);
        let status = chrome.map(|state| state.status.clone());
        let suggestions = scope.bond(move || {
            let value = draft.get();
            if value.trim().is_empty() {
                return Vec::new();
            }
            let value = value.to_lowercase();
            let mut matcher = nucleo::Matcher::new(nucleo::Config::DEFAULT);
            let pattern = nucleo::pattern::Pattern::parse(
                &value,
                nucleo::pattern::CaseMatching::Ignore,
                nucleo::pattern::Normalization::Smart,
            );
            visits.with(|rows| {
                let urls = rows
                    .iter()
                    .map(|entry| entry.url.as_str())
                    .collect::<Vec<_>>();
                let mut seen = std::collections::HashSet::new();
                pattern
                    .match_list(urls, &mut matcher)
                    .into_iter()
                    .filter(|(url, _)| seen.insert(*url))
                    .take(5)
                    .map(|(url, _)| url.to_owned())
                    .collect::<Vec<_>>()
            })
        });
        let tab_commands = ui_commands.clone();
        let submit = ui_commands.clone();
        let suggest = ui_commands.clone();
        let controls = ui_commands.clone();
        let mut ui = col().class("browser").fill((
            row().class("tabs").fill((
                each(tabs).key(|entry| entry.id).children(move |entry| {
                    let label = entry.value;
                    let id = *entry.key();
                    row()
                        .class(label.map(|label| {
                            if label.active {
                                "tab selected".to_owned()
                            } else {
                                "tab".to_owned()
                            }
                        }))
                        .fill((
                            when(label.map(|state| state.favicon.is_some()), move || {
                                image().class("favicon").decorative().source(
                                    label.map(|state| state.favicon.clone().unwrap_or_default()),
                                )
                            }),
                            button_command(
                                label.map(|label| label.title.clone()),
                                tab_commands.clone(),
                                move || Command::Select(id),
                            ),
                            button_command("×", tab_commands.clone(), move || Command::Close(id))
                                .name("Close tab"),
                        ))
                }),
                button_command("+", controls.clone(), || {
                    Command::Open(address_request(HOME).unwrap())
                })
                .name("New tab"),
            )),
            row().class("toolbar").fill((
                button_command("‹", controls.clone(), || Command::Back)
                    .enabled(back)
                    .name("Back"),
                button_command("›", controls.clone(), || Command::Forward)
                    .enabled(forward)
                    .name("Forward"),
                button_command("Reload", controls.clone(), || Command::Reload),
                button_command("Stop", controls.clone(), || Command::Stop).enabled(loading),
                input()
                    .class("address")
                    .name("Address or search")
                    .node_ref(input_node)
                    .value("")
                    .on(value_changed, move |event| {
                        if let Event::ValueChanged { value, .. } = event {
                            draft.revise(|current| *current = value);
                        }
                    })
                    .on(commit, move |event| {
                        if let Event::Commit { value, .. } = event {
                            draft.revise(String::clear);
                            let _ = submit.send(Command::Submit(value));
                        }
                    }),
                button_command("Go", controls.clone(), move || {
                    Command::Submit(draft.get_untracked())
                }),
                button_command("History", controls.clone(), || {
                    Command::Submit("about:history".into())
                }),
                button_command("Source", controls.clone(), || Command::Source),
                button_command("Screenshot", controls.clone(), || Command::Screenshot),
                button_command("Open externally", controls.clone(), || Command::External),
                #[cfg(feature = "scene-capture")]
                button_command("Export scene", controls, || Command::CaptureScene),
            )),
            col()
                .class("suggestions")
                .fill(each(suggestions).key(Clone::clone).children(move |entry| {
                    let url = entry.key().clone();
                    let sender = suggest.clone();
                    button().label(url.clone()).on(activate, move |_| {
                        draft.revise(String::clear);
                        let _ = sender.send(Command::Submit(url.clone()));
                    })
                })),
            view().class("page").node_ref(surface),
            text().class("status").content(status),
        ));
        ui.build(scope)
    }))?;
    let _ = commands.send(Command::Open(initial));
    Ok((app, commands))
}

#[cfg(test)]
mod tests;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let initial = std::env::args()
        .nth(1)
        .and_then(|value| address_request(&value))
        .unwrap_or_else(|| address_request(HOME).unwrap());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let _network = runtime.enter();
    let (app, _commands) = browser_window(initial, HistoryStore::open())?;
    let mut shell = Shell::new()?;
    shell.add_window(app, WindowAttributes::default().with_title("Glory Browser"));
    shell.run()?;
    Ok(())
}
