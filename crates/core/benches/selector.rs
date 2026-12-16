//! Measure row-owned selection channels separately from DOM work.
use std::hint::black_box;
use std::time::Instant;

use glory_core::Runtime;

fn main() {
    const ROWS: usize = 1000;
    let runtime = Runtime::new();
    let owner = runtime.owner();
    let source = owner.cage(None::<usize>);
    let selector = owner.selector(source).unwrap();
    runtime.flush().unwrap();
    let baseline = runtime.stats().nodes;
    println!("register_ns,bind_and_flush_ns,switch_100_ns,retire_ns");
    for round in 0..30 {
        let rows: Vec<_> = (0..ROWS).map(|_| owner.child()).collect();
        let mut handles = Vec::with_capacity(ROWS);
        let start = Instant::now();
        for (i, row) in rows.iter().enumerate() {
            handles.push(row.enter(|| selector.selected(i)));
        }
        let register = start.elapsed().as_nanos();
        assert_eq!(selector.stats().unwrap().channels, ROWS);

        let start = Instant::now();
        for (row, selected) in rows.iter().zip(handles.iter().cloned()) {
            row.binding(move || {
                black_box(selected.get());
            });
        }
        runtime.flush().unwrap();
        let bind = start.elapsed().as_nanos();

        source.revise(|value| *value = Some(1));
        runtime.flush().unwrap();
        let start = Instant::now();
        for i in 0..100 {
            source.revise(|value| *value = Some(if i % 2 == 0 { ROWS - 2 } else { 1 }));
            runtime.flush().unwrap();
        }
        let switch = start.elapsed().as_nanos();
        assert!(handles[1].get() && !handles[ROWS - 2].get());
        drop(handles);

        let start = Instant::now();
        drop(rows);
        let retire = start.elapsed().as_nanos();
        assert_eq!(runtime.stats().nodes, baseline);
        assert_eq!(selector.stats().unwrap().channels, 0);
        if round >= 5 {
            println!("{register},{bind},{switch},{retire}");
        }
    }
}
