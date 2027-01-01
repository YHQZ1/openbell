use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use openbell_sequencer::{Entry, Header, Log};

const ENTRY_BYTES: usize = 48;
const BATCH_SIZES: [usize; 4] = [1, 10, 100, 1_000];
const HEADER: Header = Header {
    trading_day: 20_270_101,
    rules_version: 1,
};

fn append(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("append");
    let directory = tempfile::tempdir().expect("a temporary folder");
    let payload = [7; ENTRY_BYTES];
    for size in BATCH_SIZES {
        let batch = vec![
            Entry {
                time: 1,
                bytes: &payload,
            };
            size
        ];
        let path = directory.path().join(format!("batch-{size}.log"));
        group.throughput(Throughput::Elements(size as u64));
        group.bench_function(BenchmarkId::from_parameter(size), |bencher| {
            bencher.iter_custom(|batches| {
                let mut log = Log::create(&path, HEADER).expect("a new log");
                let start = Instant::now();
                for _ in 0..batches {
                    black_box(log.append(1, &batch).expect("a confirmed batch"));
                }
                let elapsed = start.elapsed();
                drop(log);
                std::fs::remove_file(&path).expect("the log can be removed");
                elapsed
            });
        });
    }
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2));
    targets = append
}
criterion_main!(benches);
