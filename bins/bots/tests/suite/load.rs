use std::thread;
use std::time::{Duration, Instant};

use openbell_bots::load::{Answers, Percentiles, Settings, Timetable, due_after, measure};

use crate::support::exchange_program;

#[test]
fn orders_fall_due_evenly_and_take_turns_between_clients() {
    let due = |client, order| due_after(client, order, 4, 1_000).as_micros();
    assert_eq!(
        [due(0, 0), due(1, 0), due(3, 0), due(0, 1), due(2, 5)],
        [0, 1_000, 3_000, 4_000, 22_000]
    );
    assert_eq!(
        due_after(0, 30_000_000, 1, 50_000),
        Duration::from_secs(600)
    );
}

#[test]
fn percentiles_are_the_times_that_many_stayed_within() {
    let times: Vec<Duration> = (1..=2_000).rev().map(Duration::from_millis).collect();
    let seen = Percentiles::of(times);
    assert_eq!(
        [seen.median, seen.p99, seen.p999, seen.max].map(|time| time.as_millis()),
        [1_000, 1_980, 1_998, 2_000]
    );
    let one = Percentiles::of(vec![Duration::from_millis(7)]);
    assert_eq!(one.median, Duration::from_millis(7));
    assert_eq!(one.p999, Duration::from_millis(7));
    let three = Percentiles::of([1, 2, 3].map(Duration::from_millis).to_vec());
    assert_eq!(three.median, Duration::from_millis(2));
    assert_eq!(three.p99, Duration::from_millis(3));
    assert_eq!(Percentiles::of(Vec::new()), Percentiles::default());
}

fn timetable(start: Instant, orders: u32) -> Timetable {
    Timetable {
        start,
        client: 0,
        clients: 1,
        rate: 100,
        orders,
    }
}

#[test]
fn a_stall_does_not_move_the_timetable() {
    let timetable = timetable(Instant::now(), 40);
    let late = timetable
        .keep(|request| {
            if request == 1 {
                thread::sleep(Duration::from_millis(200));
            }
            Ok::<(), ()>(())
        })
        .unwrap();
    let took = timetable.start.elapsed();
    assert_eq!(late.len(), 40);
    assert!(late[1] >= Duration::from_millis(180), "{late:?}");
    assert!(late[10] >= Duration::from_millis(90), "{late:?}");
    assert!(late[39] < Duration::from_millis(60), "{late:?}");
    assert!(took >= Duration::from_millis(390), "{took:?}");
    assert!(took < Duration::from_millis(520), "{took:?}");
    assert_eq!(timetable.keep(|_| Err("stop")), Err("stop"));
}

#[test]
fn a_delay_is_counted_from_when_the_order_was_due_and_only_once() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let mut answers = Answers::new(timetable(start, 2));
    answers.answered(2, at(500));
    answers.answered(2, at(900));
    answers.answered(0, at(900));
    answers.answered(3, at(900));
    assert!(!answers.complete());
    assert_eq!(answers.last(), Some(at(500)));
    answers.answered(1, at(700));
    assert!(answers.complete());
    assert_eq!(
        answers.into_delays(),
        [Duration::from_millis(490), Duration::from_millis(700)]
    );
}

#[test]
fn a_short_load_run_answers_every_order_and_passes_its_checks() {
    let folder = tempfile::tempdir().unwrap();
    let measured = measure(&Settings {
        exchange: exchange_program().to_path_buf(),
        folder: folder.path().to_path_buf(),
        rate: 400,
        clients: 3,
        seconds: 2,
        three_machines: false,
    })
    .unwrap();
    assert_eq!(measured.checked, Ok(()));
    assert_eq!((measured.sent, measured.answered), (798, 798));
    assert_eq!(measured.rejected, 0);
    assert!(measured.trades > 50, "{measured:?}");
    assert!(
        (200..=410).contains(&measured.answered_a_second),
        "{measured:?}"
    );
    assert!(measured.delay.median > Duration::ZERO);
    assert!(measured.delay.max < Duration::from_secs(5));
    assert!(measured.delay.median <= measured.delay.p99);
}

#[test]
fn a_load_run_leaves_other_files_in_its_folder_alone() {
    let folder = tempfile::tempdir().unwrap();
    let kept = folder.path().join("kept");
    std::fs::write(&kept, "mine").unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_openbell-load"))
        .args(["--rates", "200", "--clients", "2", "--seconds", "1"])
        .arg("--exchange")
        .arg(exchange_program())
        .arg("--folder")
        .arg(folder.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "mine");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn a_short_load_run_on_three_machines_passes_its_checks() {
    let folder = tempfile::tempdir().unwrap();
    let measured = measure(&Settings {
        exchange: exchange_program().to_path_buf(),
        folder: folder.path().to_path_buf(),
        rate: 400,
        clients: 2,
        seconds: 2,
        three_machines: true,
    })
    .unwrap();
    assert_eq!(measured.checked, Ok(()));
    assert_eq!((measured.sent, measured.answered), (800, 800));
    assert_eq!(measured.rejected, 0);
}
