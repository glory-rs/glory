use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::task::{Context, Waker};
use std::time::{Duration, Instant};

use apace_dom::Document;
use apace_traits::events::{
    ApacePointerEvent, ApacePointerId, MouseEventButton, MouseEventButtons, PointerCoords, UiEvent,
};

use super::*;

#[track_caller]
fn until(app: &WindowApp, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    let context = Context::from_waker(Waker::noop());
    loop {
        app.observe(&context).unwrap();
        if ready() {
            return;
        }
        assert!(Instant::now() < deadline, "native browser did not settle");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn title(app: &WindowApp) -> Option<String> {
    app.renderer().inspect(|doc| {
        let node = *doc.sub_document_node_ids().first()?;
        let child = doc.subdoc(node)?.inner();
        Some(child.find_title_node()?.text_content())
    })
}

fn click_page_link(app: &mut WindowApp, id: &str) {
    let (x, y) = app.renderer().inspect(|doc| {
        let node = doc.sub_document_node_ids()[0];
        let pane = doc.get_client_bounding_rect(node).unwrap();
        let child = doc.subdoc(node).unwrap().inner();
        let link = child.get_element_by_id(id).unwrap();
        let rect = child.get_client_bounding_rect(link).unwrap();
        (
            (pane.x + rect.x + rect.width / 2.) as f32,
            (pane.y + rect.y + rect.height / 2.) as f32,
        )
    });
    let mut event = ApacePointerEvent {
        id: ApacePointerId::Mouse,
        is_primary: true,
        coords: PointerCoords {
            page_x: x,
            page_y: y,
            client_x: x,
            client_y: y,
            screen_x: x,
            screen_y: y,
        },
        button: MouseEventButton::Main,
        buttons: MouseEventButtons::Primary,
        mods: Default::default(),
        details: Default::default(),
        element: Default::default(),
        active_pointers: Default::default(),
    };
    app.handle_ui_event(UiEvent::PointerDown(event.clone()));
    event.buttons = MouseEventButtons::empty();
    app.handle_ui_event(UiEvent::PointerUp(event));
}

#[test]
fn window_renders_documents_and_preserves_tab_navigation() {
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = http.local_addr().unwrap();
    http.set_nonblocking(true).unwrap();
    let (stop, stopped) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        while matches!(
            stopped.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ) {
            let Ok((mut connection, _)) = http.accept() else {
                std::thread::sleep(Duration::from_millis(4));
                continue;
            };
            connection.set_nonblocking(false).unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = String::new();
            if BufReader::new(&connection).read_line(&mut request).is_err() {
                continue;
            }
            let body = match request.split_ascii_whitespace().nth(1) {
                Some("/first") => {
                    "<title>First page</title><style>html{background:#42cf6d}</style><a id='next' href='/second'>Next page</a>"
                }
                Some("/second") => {
                    "<title>Second page</title><p>Second page content</p><a id='clear' href='about:clear-history'>Clear</a>"
                }
                _ => "",
            };
            let _ = write!(
                connection,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let disk = HistoryStore::in_memory().unwrap();
    let first = address_request(&format!("http://{address}/first")).unwrap();
    let (mut app, send) = browser_window(first, disk.clone()).unwrap();
    app.renderer().set_viewport(900, 560, 1.).unwrap();
    until(&app, || title(&app).as_deref() == Some("First page"));
    let mut raster = glory::apace::Raster::new();
    raster.draw(app.renderer()).unwrap();
    assert!(
        raster
            .pixels()
            .as_chunks::<4>()
            .0
            .contains(&[66, 207, 109, 255])
    );
    click_page_link(&mut app, "next");
    until(&app, || title(&app).as_deref() == Some("Second page"));
    send.send(Command::Back).unwrap();
    until(&app, || title(&app).as_deref() == Some("First page"));
    send.send(Command::Forward).unwrap();
    until(&app, || title(&app).as_deref() == Some("Second page"));
    send.send(Command::Open(address_request(HOME).unwrap()))
        .unwrap();
    until(&app, || title(&app).as_deref() == Some("New Tab"));
    send.send(Command::Select(0)).unwrap();
    until(&app, || title(&app).as_deref() == Some("Second page"));
    send.send(Command::Close(1)).unwrap();
    send.send(Command::Source).unwrap();
    until(&app, || title(&app).as_deref() == Some("Page source"));
    until(&app, || {
        disk.load_recent(10)
            .iter()
            .any(|entry| entry.title == "Second page")
    });
    raster.draw(app.renderer()).unwrap();
    assert_eq!(raster.frame().unwrap().width, 900);
    assert!(
        raster
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] > 0)
    );
    send.send(Command::Select(0)).unwrap();
    until(&app, || title(&app).as_deref() == Some("Second page"));
    raster.draw(app.renderer()).unwrap();
    click_page_link(&mut app, "clear");
    let context = Context::from_waker(Waker::noop());
    app.observe(&context).unwrap();
    assert_eq!(title(&app).as_deref(), Some("Second page"));
    assert!(!disk.load_recent(10).is_empty());
    send.send(Command::Submit("about:history".into())).unwrap();
    until(&app, || title(&app).as_deref() == Some("History"));
    raster.draw(app.renderer()).unwrap();
    click_page_link(&mut app, "clear");
    until(&app, || disk.load_recent(10).is_empty());
    stop.send(()).unwrap();
    server.join().unwrap();
}
