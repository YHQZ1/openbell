use openbell_raft::{Append, Appended, Message};

use crate::cluster::{A, B, C, Cluster};

#[test]
fn a_batch_is_committed_by_the_leader_and_one_follower() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    cluster.propose(A, 5);
    cluster.settle();
    assert_eq!(cluster.on(A).committed, 6);
}

#[test]
fn the_leader_counts_its_own_disk_only_once_saved() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    cluster.hold_saves(A);
    cluster.propose(A, 1);
    cluster.settle();
    assert_eq!(
        cluster.last(B),
        2,
        "the batch is sent while the leader saves"
    );
    assert_eq!(cluster.on(A).committed, 1);

    cluster.finish_saves(A);
    assert_eq!(cluster.on(A).committed, 2);
}

#[test]
fn a_follower_acknowledges_only_once_saved() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    cluster.hold_saves(B);
    cluster.propose(A, 1);
    cluster.settle();
    assert_eq!(cluster.on(A).committed, 1);

    cluster.finish_saves(B);
    cluster.settle();
    assert_eq!(cluster.on(A).committed, 2);
}

#[test]
fn an_entry_of_an_earlier_term_is_not_committed_by_counting() {
    let mut cluster = Cluster::led_by_a();

    cluster.cut_off(A);
    cluster.propose(A, 1);
    cluster.take(A);

    cluster.tick_after(B, 700);
    cluster.deliver_from(B);
    cluster.deliver_from(C);
    cluster.deliver_from(B);
    cluster.deliver_from(C);
    assert_eq!(
        cluster.last(B),
        2,
        "B leads term 2 and has its empty message"
    );
    cluster.take(B);

    cluster.heal();
    cluster.cut_off(B);
    cluster.heartbeats(A, 13);
    assert!(!cluster.on(A).leading);
    cluster.elect(A);
    for _ in 0..3 {
        if cluster.on(A).raft.term() < 3 {
            cluster.elect(A);
        }
    }
    assert_eq!(cluster.on(A).raft.term(), 3);

    assert_eq!(
        cluster.last(C),
        3,
        "C has the old entry and the new empty one"
    );
    assert_eq!(cluster.on(A).committed, 3);
}

#[test]
fn an_old_entry_on_two_disks_waits_for_the_new_terms_own() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(A);
    cluster.propose(A, 1);
    cluster.take(A);
    cluster.heartbeats(A, 13);
    cluster.heal();
    cluster.cut_off(B);

    cluster.tick_after(A, 700);
    cluster.deliver_from(A);
    cluster.deliver_from(C);
    cluster.deliver_from(A);
    cluster.deliver_from(C);
    let mut to_c = cluster.take(A);
    to_c.retain(|&(to, _)| to == C);
    for (_, message) in to_c {
        cluster.deliver(A, C, message);
    }
    for (to, message) in cluster.take(C) {
        cluster.deliver(C, to, message);
    }
    for (to, message) in cluster.take(A) {
        let carries_new_term = matches!(
            message,
            Message::Append(Append { batch: Some(batch), .. }) if batch.term > 1
        );
        if to == C && !carries_new_term {
            cluster.deliver(A, C, message);
        }
    }
    for (to, message) in cluster.take(C) {
        cluster.deliver(C, to, message);
    }
    assert_eq!(
        cluster.last(C),
        2,
        "C has the old entry and not yet the new"
    );
    assert_eq!(cluster.on(A).committed, 1);
}

#[test]
fn a_rejection_does_not_make_the_leader_send_the_same_batches_again_and_again() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    for _ in 0..8 {
        cluster.propose(A, 1);
    }
    let mut to_b = cluster.take(A);
    to_b.retain(|&(to, _)| to == B);
    for (_, message) in to_b.into_iter().rev() {
        cluster.deliver(A, B, message);
    }
    for (to, message) in cluster.take(B) {
        cluster.deliver(B, to, message);
    }
    let again = cluster.take(A).iter().filter(|&&(to, _)| to == B).count();
    assert!(
        again <= 10,
        "{again} messages after one round of rejections"
    );

    cluster.heartbeats(A, 2);
    assert_eq!(cluster.on(A).committed, 9);
}

#[test]
fn after_a_rejection_the_leader_sends_one_batch_at_a_time() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    cluster.propose(A, 1);
    cluster.take(A);
    for _ in 0..3 {
        cluster.propose(A, 1);
    }
    let mut to_b = cluster.take(A);
    to_b.retain(|&(to, _)| to == B);
    cluster.deliver(A, B, to_b[0].1);
    for (to, message) in cluster.take(B) {
        cluster.deliver(B, to, message);
    }
    let batches = cluster
        .take(A)
        .iter()
        .filter(|(_, message)| matches!(message, Message::Append(Append { batch: Some(_), .. })))
        .count();
    assert_eq!(batches, 1);
}

#[test]
fn a_delayed_shorter_batch_does_not_remove_what_follows_it() {
    let mut cluster = Cluster::led_by_a();
    cluster.propose(A, 1);
    let first = cluster.take(A);
    for &(to, message) in &first {
        cluster.deliver(A, to, message);
    }
    cluster.settle();
    cluster.propose(A, 1);
    cluster.settle();
    assert_eq!(cluster.last(B), 3);

    for &(to, message) in &first {
        cluster.deliver(A, to, message);
    }
    assert_eq!(cluster.last(B), 3);
}

#[test]
fn a_follower_that_was_away_catches_up() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    for _ in 0..40 {
        cluster.propose(A, 2);
    }
    cluster.settle();
    cluster.heal();
    cluster.heartbeats(A, 3);
    assert_eq!(cluster.last(C), 81);
    assert_eq!(cluster.on(C).committed, 81);
}

#[test]
fn a_reply_from_an_old_term_is_not_counted() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(A);
    cluster.elect(B);
    cluster.heal();
    cluster.cut_off(C);
    cluster.cut_off(A);
    cluster.propose(B, 1);
    let round = cluster
        .take(B)
        .into_iter()
        .find_map(|(to, message)| match message {
            Message::Append(Append { round, .. }) if to == C => Some(round),
            _ => None,
        })
        .expect("the leader wrote to C");
    let late = Message::Appended(Appended {
        term: 1,
        round,
        accepted: true,
        through: 3,
        sure: true,
        nonce: 7,
    });
    cluster.deliver(C, B, late);
    assert_eq!(cluster.on(B).committed, 2);
}

#[test]
fn a_leader_knows_how_many_batches_each_follower_lacks() {
    for behind in [B, C] {
        let mut cluster = Cluster::led_by_a();
        cluster.cut_off(behind);
        for _ in 0..3 {
            cluster.propose(A, 5);
            cluster.settle();
        }
        assert!(cluster.on(A).raft.a_follower_is_behind_by(2), "{behind:?}");
        assert!(!cluster.on(A).raft.a_follower_is_behind_by(3), "{behind:?}");
        assert!(!cluster.on(B).raft.a_follower_is_behind_by(0));

        cluster.tick_after(A, 599);
        assert!(cluster.on(A).raft.a_follower_is_behind_by(2), "{behind:?}");
        cluster.settle();
        cluster.tick_after(A, 1);
        assert!(!cluster.on(A).raft.a_follower_is_behind_by(0), "{behind:?}");

        cluster.heal();
        cluster.heartbeats(A, 2);
        assert!(!cluster.on(A).raft.a_follower_is_behind_by(0), "{behind:?}");
    }
}
