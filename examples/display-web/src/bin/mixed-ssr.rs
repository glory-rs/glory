#[cfg(not(target_arch = "wasm32"))]
#[path = "../mixed.rs"]
mod mixed;
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let snapshot = g::ssr::snapshot_with(|scope| mixed::view(&mixed::Model::new(scope))).unwrap();
    println!("{}", snapshot.html);
}
#[cfg(target_arch = "wasm32")]
fn main() {}
