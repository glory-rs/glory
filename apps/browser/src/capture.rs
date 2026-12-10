use anyrender::Scene;
use anyrender_serialize::{ArchiveError, SceneArchive, SerializeConfig};
use glory::apace::Renderer;
use glory::render::{Error, NodeId};

pub(crate) fn save_page_scene(renderer: &Renderer, surface: NodeId) -> Result<(), Error> {
    let mut scene = Scene::new();
    if renderer.paint_subdocument(surface, &mut scene)?.is_none() {
        return Ok(());
    }
    tokio::task::spawn_blocking(move || {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("AnyRender scene", &["scene"])
            .set_file_name("page.scene")
            .save_file()
            && let Err(error) = (|| -> Result<(), Box<dyn std::error::Error>> {
                let archive = archive(&scene)?;
                archive.serialize(std::fs::File::create(path)?)?;
                Ok(())
            })()
        {
            eprintln!("Could not save page scene: {error}");
        }
    });
    Ok(())
}

fn archive(scene: &Scene) -> Result<SceneArchive, ArchiveError> {
    let config = SerializeConfig::new()
        .with_woff2_fonts(true)
        .with_subset_fonts(true);
    SceneArchive::from_scene(scene, &config)
}

#[cfg(test)]
mod tests {
    use anyrender::PaintScene;
    use anyrender_vello_cpu::VelloCpuImageRenderer;
    use apace_dom::DocumentConfig;
    use apace_html::HtmlDocument;
    use glory::apace::shell::WindowApp;
    use glory::prelude::*;

    use super::*;

    #[test]
    fn page_scene_round_trips_and_replays_without_browser_chrome() {
        let app = WindowApp::new();
        let surface = std::rc::Rc::new(std::cell::Cell::new(None));
        let mounted_surface = surface.clone();
        app.mount(widget(move |scope| {
            let node = scope.cage(None);
            mounted_surface.set(Some(node));
            view().class("capture-pane").node_ref(node).build(scope)
        }))
        .unwrap();
        let renderer = app.renderer();
        renderer.set_css(".capture-pane { width: 100px; height: 60px; }");
        renderer.set_viewport(160, 90, 1.).unwrap();
        let id = surface.take().unwrap().get_untracked().unwrap();
        let page = HtmlDocument::from_html(
            "<style>html { background: #42cf6d; }</style><p>Replay</p>",
            DocumentConfig::default(),
        );
        renderer.set_subdocument(id, Some(Box::new(page))).unwrap();

        let mut scene = Scene::new();
        let (width, height) = renderer.paint_subdocument(id, &mut scene).unwrap().unwrap();
        assert_eq!((width, height), (100, 60));
        let mut bytes = std::io::Cursor::new(Vec::new());
        archive(&scene).unwrap().serialize(&mut bytes).unwrap();
        bytes.set_position(0);
        let replay = SceneArchive::deserialize(bytes)
            .unwrap()
            .to_scene()
            .unwrap();
        let pixels = anyrender::render_to_buffer::<VelloCpuImageRenderer, _>(
            |out| out.append_scene(replay, Default::default()),
            width,
            height,
        );
        let pixels = pixels.as_chunks::<4>().0;
        assert!(pixels.contains(&[66, 207, 109, 255]));
        assert!(pixels.contains(&[0, 0, 0, 255]));
    }
}
