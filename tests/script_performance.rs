use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use sqltools_rust::script::{at_cursor, split};

const STATEMENTS: usize = 20_000;

fn median<T>(iterations: u32, operation: impl Fn() -> T) -> Duration {
    let mut samples = [Duration::ZERO; 9];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..iterations {
            black_box(operation());
        }
        *sample = start.elapsed() / iterations;
    }
    samples.sort_unstable();
    samples[4]
}

#[test]
#[ignore = "reports optimized parser timings on the current machine"]
fn worksheet_parser() {
    let single_line = "select 1 from dual; ".repeat(STATEMENTS);
    let lines = "select 1 from dual;\n".repeat(STATEMENTS);
    assert_eq!(split(&single_line).len(), STATEMENTS);
    assert_eq!(split(&lines).len(), STATEMENTS);

    let workloads = [
        (
            "split one line",
            median(1, || split(black_box(&single_line))),
        ),
        (
            "split separate lines",
            median(1, || split(black_box(&lines))),
        ),
        (
            "resolve first statement",
            median(1_000, || at_cursor(black_box(&lines), black_box(4))),
        ),
        (
            "resolve last statement",
            median(1, || {
                at_cursor(black_box(&lines), black_box(lines.len() - 5))
            }),
        ),
    ];
    for (label, duration) in workloads {
        println!(
            "{STATEMENTS} statements, {label}: {:.6} ms",
            duration.as_secs_f64() * 1_000.0
        );
    }
}
