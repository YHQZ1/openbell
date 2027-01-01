use openbell_raft::Message;

use crate::cluster::{A, B, C, Cluster};

#[test]
fn three_new_machines_elect_a_leader_which_commits_its_empty_message() {
    let cluster = Cluster::led_by_a();
    assert_eq!(cluster.on(A).committed, 1);
    assert_eq!(cluster.on(B).committed, 1);
    assert_eq!(cluster.on(C).raft.term(), 1);
}

#[test]
fn two_new_machines_cannot_elect_a_leader() {
    let mut cluster = Cluster::new();
    cluster.cut_off(C);
    for _ in 0..5 {
        cluster.elect(A);
        cluster.elect(B);
    }
    assert!(!cluster.on(A).leading);
    assert!(!cluster.on(B).leading);
    assert_eq!(cluster.on(A).raft.term(), 0, "a trial starts no term");
}

#[test]
fn two_sure_machines_elect_a_leader_without_the_third() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(A);
    cluster.elect(B);
    assert!(cluster.on(B).leading);
    assert_eq!(cluster.on(B).raft.term(), 2);
}

#[test]
fn a_machine_that_hears_the_leader_refuses_the_trial() {
    let mut cluster = Cluster::led_by_a();
    cluster.tick_after(B, 250);
    cluster.tick_after(A, 0);
    cluster.settle();
    cluster.now += 100;
    cluster.run(C, |raft, now, out| raft.tick(now + 600, out));
    cluster.settle();
    assert_eq!(cluster.on(C).raft.term(), 1);
    assert!(cluster.on(A).leading);
}

#[test]
fn a_vote_is_sent_only_once_the_ballot_is_saved() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(A);
    cluster.tick_after(B, 700);
    cluster.deliver_from(B);
    cluster.deliver_from(C);
    cluster.hold_saves(C);
    cluster.deliver_from(B);
    assert_eq!(cluster.take(C), []);

    cluster.finish_saves(C);
    let sent = cluster.take(C);
    assert!(
        matches!(sent[..], [(_, Message::Vote { granted: true, .. })]),
        "{sent:?}"
    );
    assert_eq!(cluster.on(C).ballot.vote, Some(B));
}

#[test]
fn a_restarted_machine_does_not_vote_twice_in_one_term() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(A);
    cluster.tick_after(B, 700);
    cluster.deliver_from(B);
    cluster.deliver_from(C);
    let requests = cluster.take(B);
    for &(to, message) in &requests {
        cluster.deliver(B, to, message);
    }
    cluster.restart(C);

    let rival = Message::AskVote {
        term: 2,
        trial: false,
        last: openbell_raft::Mark { term: 9, number: 9 },
        candidacy: 1,
    };
    cluster.take(C);
    cluster.deliver(A, C, rival);
    let sent = cluster.take(C);
    assert!(
        matches!(sent[..], [(_, Message::Vote { granted: false, .. })]),
        "{sent:?}"
    );
}

#[test]
fn a_leader_that_hears_from_neither_follower_steps_down() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(A);
    cluster.heartbeats(A, 11);
    assert!(cluster.on(A).leading);
    cluster.heartbeats(A, 2);
    assert!(!cluster.on(A).leading);
}
