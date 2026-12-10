#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod cells;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod tasks;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn gallery() -> impl glory::ui::Widget {
    use glory::prelude::*;
    col().class("gallery").fill((
        widget(tasks::counter),
        widget(tasks::temperature),
        widget(tasks::flight),
        widget(tasks::timer),
        widget(tasks::crud),
        widget(tasks::circles),
        widget(cells::mount),
    ))
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use glory::apace::shell::{Shell, WindowApp, WindowAttributes};

    let app = WindowApp::new();
    app.renderer().set_css(
        ".gallery{height:100vh;overflow:auto;padding:18px;gap:22px;font:14px system-ui}
        .task{border:1px solid #ced5df;border-radius:5px;padding:12px;gap:6px}
        .task input,.task button{padding:4px;font:inherit}.task-title{font-weight:700}
        .cells{gap:2px}.cell-line{gap:2px}.cell{width:90px;text-align:left;overflow:hidden}
        .drawing{position:relative;width:480px;height:260px;border:1px solid #6a7483;overflow:hidden}
        .circle{pointer-events:none;background:#e4edf9;border:1px solid #244370}
        .selected-circle{background:#8db6ee}",
    );
    app.mount(gallery())?;
    let mut shell = Shell::new()?;
    shell.add_window(
        app,
        WindowAttributes::default().with_title("Seven GUIs with Glory"),
    );
    shell.run()?;
    Ok(())
}

#[cfg(all(
    test,
    any(target_os = "windows", target_os = "macos", target_os = "linux")
))]
#[test]
fn the_native_gallery_mounts_all_seven_tasks() {
    let app = glory::apace::shell::WindowApp::new();
    app.renderer().set_viewport(1100, 960, 1.).unwrap();
    app.mount(gallery()).unwrap();
    app.observe(&std::task::Context::from_waker(std::task::Waker::noop()))
        .unwrap();
    let tree = app.app().tree();
    assert_eq!(tree.node(tree.roots()[0]).unwrap().children.len(), 7);
    assert!(app.renderer().stats().layouts > 0);
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("seven-guis requires Windows, macOS or Linux");
}
