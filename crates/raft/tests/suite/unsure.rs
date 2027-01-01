use openbell_raft::{Append, Appended, Ballot, Message};

use crate::cluster::{A, B, C, Cluster};

#[test]
fn a_machine_that_lost_its_disk_counts_again_once_caught_up() {
    let mut cluster = Cluster::led_by_a();
    cluster.propose(A, 3);
    cluster.settle();
    cluster.lose_disk(B);
    assert_eq!(cluster.on(B).ballot, Ballot::LOST);

    cluster.heartbeats(A, 5);
    assert!(!cluster.on(B).ballot.unsure);
    assert_eq!(cluster.last(B), 4);
}

#[test]
fn a_machine_cannot_count_again_while_the_third_is_away() {
    let mut cluster = Cluster::led_by_a();
    cluster.lose_disk(B);
    cluster.cut_off(C);
    cluster.heartbeats(A, 5);
    assert_eq!(cluster.last(B), 1);
    assert!(cluster.on(B).ballot.unsure);

    cluster.propose(A, 1);
    cluster.settle();
    assert_eq!(cluster.on(A).committed, 1, "B's disk does not count");
}

#[test]
fn an_old_request_for_a_vote_does_not_make_an_unsure_machine_sure() {
    let mut cluster = Cluster::new();
    cluster.tick_after(A, 700);
    cluster.deliver_from(A);
    cluster.deliver_from(B);
    cluster.deliver_from(C);
    let old_requests = cluster.take(A);
    for &(to, message) in &old_requests {
        cluster.deliver(A, to, message);
    }
    cluster.deliver_from(B);
    cluster.deliver_from(C);
    let old_appends = cluster.take(A);
    for &(to, message) in &old_appends {
        cluster.deliver(A, to, message);
    }
    cluster.settle();
    cluster.heartbeats(A, 3);

    cluster.cut_off(A);
    cluster.elect(C);
    cluster.propose(C, 1);
    cluster.settle();
    assert_eq!(cluster.on(C).committed, 3, "committed by C and B without A");

    cluster.lose_disk(B);
    for &(to, message) in old_requests.iter().chain(&old_appends) {
        if to == B {
            cluster.deliver(A, B, message);
        }
    }
    assert_eq!(cluster.last(B), 1, "B has caught up with all A ever had");
    assert!(cluster.on(B).ballot.unsure);
}

#[test]
fn old_votes_do_not_elect_a_machine_that_lost_its_disk() {
    let mut cluster = Cluster::new();
    cluster.tick_after(A, 700);
    cluster.deliver_from(A);
    let mut old_votes = vec![(B, cluster.take(B)), (C, cluster.take(C))];
    for (from, votes) in &old_votes {
        for &(to, message) in votes {
            cluster.deliver(*from, to, message);
        }
    }
    cluster.deliver_from(A);
    for from in [B, C] {
        let votes = cluster.take(from);
        for &(to, message) in &votes {
            cluster.deliver(from, to, message);
        }
        old_votes.push((from, votes));
    }
    assert_eq!(cluster.on(A).raft.term(), 1);

    cluster.lose_disk(A);
    cluster.tick_after(A, 700);
    cluster.take(A);
    for (from, votes) in old_votes {
        for (_, message) in votes {
            cluster.deliver(from, A, message);
        }
    }
    assert!(!cluster.on(A).leading);
    assert_eq!(cluster.last(A), 0);
}

#[test]
fn followers_that_forgot_their_votes_are_not_left_unsure_for_ever() {
    let mut cluster = Cluster::new();
    cluster.tick_after(A, 700);
    for _ in 0..2 {
        cluster.deliver_from(A);
        cluster.deliver_from(B);
        cluster.deliver_from(C);
    }
    cluster.take(A);
    cluster.restart(B);
    cluster.restart(C);

    cluster.heartbeats(A, 5);
    assert_eq!(cluster.last(B), 1);
    assert!(cluster.on(B).ballot.unsure && cluster.on(C).ballot.unsure);

    cluster.heartbeats(A, 12);
    assert_eq!(cluster.on(A).raft.term(), 1);
    cluster.elect(A);
    cluster.heartbeats(A, 3);
    assert!(cluster.on(A).leading);
    assert!(!cluster.on(B).ballot.unsure && !cluster.on(C).ballot.unsure);
}

#[test]
fn a_match_reported_while_unsure_is_not_counted() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    cluster.tick_after(A, 50);
    let round_to_b = |sent: Vec<(openbell_raft::Id, Message)>| {
        sent.into_iter()
            .find_map(|(to, message)| match message {
                Message::Append(Append { round, .. }) if to == B => Some(round),
                _ => None,
            })
            .expect("the leader wrote to B")
    };
    let earlier = round_to_b(cluster.take(A));
    cluster.heartbeats(A, 1);
    cluster.hold_saves(A);
    cluster.propose(A, 1);
    cluster.take(A);
    cluster.finish_saves(A);

    let late = Message::Appended(Appended {
        term: 1,
        round: earlier,
        accepted: true,
        through: 2,
        sure: false,
        nonce: 7,
    });
    cluster.deliver(B, A, late);
    assert_eq!(cluster.on(A).committed, 1);
}
