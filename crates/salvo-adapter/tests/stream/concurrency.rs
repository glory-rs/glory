use std::collections::HashSet;
use std::time::Instant;

use super::*;

// Run explicitly in release mode. Wall-clock measurements are observations,
// while admission, concurrent ownership and cleanup are checked on every run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "loopback streaming concurrency measurement"]
async fn measure_stream_concurrency() {
    for concurrency in [1, 8, 32] {
        let renderer = StreamRenderer::new(concurrency).unwrap();
        let workers = Arc::new(Mutex::new(HashSet::new()));
        let mut senders = Vec::new();
        let mut metrics = Vec::new();
        let mut factories = Vec::<Factory>::new();
        for _ in 0..concurrency {
            let (sender, gate) = gate();
            senders.push(sender);
            metrics.push(gate.1.clone());
            let workers = workers.clone();
            factories.push(Box::new(move || {
                workers.lock().unwrap().insert(std::thread::current().id());
                pending_stream(vec![gate], Default::default())
            }));
        }
        let (address, handle, server) = listen(renderer.clone(), factories).await;
        let clients = futures_util::future::join_all((0..concurrency).map(|_| async {
            let start = Instant::now();
            let mut socket = connect(address).await;
            read_until(&mut socket, "\"kind\":\"start\"").await;
            (socket, start.elapsed())
        }))
        .await;
        let (clients, shell): (Vec<_>, Vec<_>) = clients.into_iter().unzip();
        until(|| metrics.iter().all(|metric| metric.polls() > 0)).await;
        assert!(matches!(
            renderer.render(page(), || unreachable!()).await,
            Err(StreamError::Busy)
        ));
        let worker_count = workers.lock().unwrap().len();

        // Keep all other permits occupied. A successful replacement proves
        // that the disconnected client's permit can serve another shell.
        let mut replacements = Vec::new();
        let mut reuse = Vec::new();
        for client in clients {
            let start = Instant::now();
            drop(client);
            let response = timeout(Duration::from_secs(5), async {
                loop {
                    match renderer
                        .render(page(), || pending_stream(vec![], Default::default()))
                        .await
                    {
                        Err(StreamError::Busy) => tokio::task::yield_now().await,
                        result => break result.unwrap(),
                    }
                }
            })
            .await
            .expect("disconnected stream kept its permit");
            reuse.push(start.elapsed());
            replacements.push(response);
        }
        until(|| {
            metrics
                .iter()
                .all(|metric| metric.cleaned() == 1 && metric.dropped.load(Ordering::SeqCst) == 1)
        })
        .await;
        drop(replacements);
        drop(senders);
        handle.stop_graceful(Some(Duration::from_secs(1)));
        server.await.unwrap().unwrap();
        let (shell_median, shell_max) = summarize(shell);
        let (reuse_median, reuse_max) = summarize(reuse);
        println!(
            "clients={concurrency} worker_threads={worker_count} shell_median_us={shell_median} shell_max_us={shell_max} reuse_median_us={reuse_median} reuse_max_us={reuse_max}"
        );
    }
}

fn summarize(mut samples: Vec<Duration>) -> (u128, u128) {
    samples.sort_unstable();
    let middle = samples.len() / 2;
    let median = if samples.len().is_multiple_of(2) {
        (samples[middle - 1] + samples[middle]) / 2
    } else {
        samples[middle]
    };
    (median.as_micros(), samples.last().unwrap().as_micros())
}
