use openbell_raft::{Action, Append, Appended, Ballot, Batch, Id, Log, Mark, Message, Raft};

use crate::cluster::{A, B, C, Cluster};

fn empty_machine(seed: u64) -> Raft {
    let ballot = Ballot {
        term: 1,
        vote: None,
        unsure: false,
    };
    Raft::new(B, ballot, Log::new(Mark::default()), seed, 0)
}

fn heartbeat() -> Append {
    Append {
        term: 1,
        round: 1,
        previous: Mark::default(),
        batch: None,
        committed: 0,
        proof: None,
    }
}

fn asks_for_votes(raft: &mut Raft, now: u64) -> bool {
    let mut actions = Vec::new();
    raft.tick(now, &mut actions);
    actions.iter().any(|action| {
        matches!(
            action,
            Action::Send {
                message: Message::AskVote { .. },
                ..
            }
        )
    })
}

fn appends(sent: &[(Id, Message)], receiver: Id) -> Vec<Append> {
    sent.iter()
        .filter_map(|&(to, message)| match message {
            Message::Append(append) if to == receiver => Some(append),
            _ => None,
        })
        .collect()
}

fn never_sent(through: u64) -> Message {
    Message::Appended(Appended {
        term: 1,
        round: 0,
        accepted: true,
        through,
        sure: true,
        nonce: 0,
    })
}

#[test]
fn a_follower_that_hears_its_leader_never_stands() {
    let mut follower = empty_machine(1);
    for now in (0..3_000).step_by(50) {
        follower.receive(now, A, Message::Append(heartbeat()), &mut Vec::new());
        assert!(!asks_for_votes(&mut follower, now), "at {now} ms");
    }
}

#[test]
fn a_machine_waits_again_after_it_votes() {
    for seed in 0..20 {
        let mut voter = empty_machine(seed);
        let request = Message::AskVote {
            term: 2,
            trial: false,
            last: Mark::default(),
            candidacy: 1,
        };
        voter.receive(299, A, request, &mut Vec::new());
        voter.saved(299, 2, &mut Vec::new());
        assert!(!asks_for_votes(&mut voter, 598), "seed {seed}");
    }
}

#[test]
fn a_clock_that_goes_back_does_not_shorten_the_wait() {
    let mut follower = empty_machine(1);
    for now in [1_000, 0] {
        follower.receive(now, A, Message::Append(heartbeat()), &mut Vec::new());
    }
    assert!(!asks_for_votes(&mut follower, 1_299));
}

#[test]
fn the_same_request_for_a_vote_gets_the_same_answer() {
    let mut cluster = Cluster::led_by_a();
    let request = Message::AskVote {
        term: 2,
        trial: false,
        last: Mark { term: 1, number: 1 },
        candidacy: 7,
    };
    cluster.deliver(B, C, request);
    let first = cluster.take(C);
    cluster.deliver(B, C, request);
    assert_eq!(cluster.take(C), first);
    assert!(
        matches!(first[..], [(B, Message::Vote { granted: true, .. })]),
        "{first:?}"
    );
}

#[test]
fn a_batch_that_cannot_follow_is_ignored() {
    let batches = [
        Batch {
            term: 1,
            first: 1,
            count: 0,
        },
        Batch {
            term: 1,
            first: 2,
            count: 1,
        },
        Batch {
            term: 2,
            first: 1,
            count: 1,
        },
    ];
    for batch in batches {
        let mut actions = Vec::new();
        let append = Append {
            batch: Some(batch),
            ..heartbeat()
        };
        empty_machine(1).receive(0, A, Message::Append(append), &mut actions);
        assert_eq!(actions, [], "{batch:?}");
    }
}

#[test]
fn a_follower_applies_only_what_it_has_saved() {
    let mut cluster = Cluster::led_by_a();
    cluster.hold_saves(B);
    cluster.propose(A, 1);
    cluster.settle();
    cluster.heartbeats(A, 1);
    assert_eq!(cluster.on(A).committed, 2);
    assert_eq!(cluster.on(B).committed, 1);

    cluster.finish_saves(B);
    assert_eq!(cluster.on(B).committed, 2);
}

#[test]
fn at_most_eight_batches_are_on_their_way_to_a_follower() {
    let mut cluster = Cluster::led_by_a();
    for _ in 0..20 {
        cluster.propose(A, 1);
    }
    let sent = appends(&cluster.take(A), B);
    assert_eq!(sent.len(), 8);
    assert!(sent.iter().all(|append| append.batch.is_some()));
}

#[test]
fn a_reply_to_a_message_this_leader_never_sent_commits_nothing() {
    let mut cluster = Cluster::led_by_a();
    cluster.propose(A, 1);
    cluster.deliver(B, A, never_sent(2));
    assert_eq!(cluster.on(A).committed, 1);
}

#[test]
fn a_reply_to_a_message_this_leader_never_sent_does_not_keep_it_leading() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(A);
    for _ in 0..13 {
        cluster.deliver(B, A, never_sent(1));
        cluster.heartbeats(A, 1);
    }
    assert!(!cluster.on(A).leading);
}

#[test]
fn a_copy_that_lost_its_disk_is_no_longer_counted() {
    let mut cluster = Cluster::led_by_a();
    cluster.cut_off(C);
    cluster.hold_saves(A);
    cluster.propose(A, 1);
    cluster.settle();
    assert_eq!(cluster.last(B), 2);

    cluster.lose_disk(B);
    cluster.tick_after(A, 50);
    cluster.deliver_from(A);
    cluster.deliver_from(B);
    cluster.finish_saves(A);
    assert_eq!(cluster.on(A).committed, 1);
}

#[test]
fn a_proof_needs_an_answer_to_a_message_sent_after_the_question() {
    let mut cluster = Cluster::led_by_a();
    cluster.lose_disk(B);
    cluster.tick_after(A, 50);
    let sent = cluster.take(A);
    for receiver in [C, B] {
        for append in appends(&sent, receiver) {
            cluster.deliver(A, receiver, Message::Append(append));
        }
        cluster.deliver_from(receiver);
    }
    let answers = appends(&cluster.take(A), B);
    assert!(!answers.is_empty());
    assert!(
        answers.iter().all(|append| append.proof.is_none()),
        "{answers:?}"
    );
}

#[test]
fn an_old_reply_does_not_make_an_unsure_machine_look_sure() {
    let mut cluster = Cluster::led_by_a();
    cluster.tick_after(A, 50);
    cluster.deliver_from(A);
    let old = cluster.take(B);
    cluster.take(C);
    cluster.lose_disk(B);
    cluster.lose_disk(C);
    cluster.heartbeats(A, 3);
    for (_, message) in old {
        cluster.deliver(B, A, message);
    }
    cluster.take(A);
    cluster.tick_after(A, 50);
    let proofs: Vec<_> = appends(&cluster.take(A), C)
        .iter()
        .filter_map(|append| append.proof)
        .collect();
    assert!(!proofs.is_empty());
    assert!(
        proofs.iter().all(|proof| !proof.third_is_sure),
        "{proofs:?}"
    );
}

fn conflict() -> Message {
    Message::Append(Append {
        term: 2,
        batch: Some(Batch {
            term: 2,
            first: 1,
            count: 1,
        }),
        committed: 1,
        ..heartbeat()
    })
}

#[test]
fn a_removed_message_does_not_make_its_replacement_look_saved() {
    let mut log = Log::new(Mark::default());
    assert!(log.push(Batch {
        term: 1,
        first: 1,
        count: 3,
    }));
    let ballot = Ballot {
        term: 1,
        vote: None,
        unsure: false,
    };
    let mut follower = Raft::new(B, ballot, log, 1, 0);
    let mut actions = Vec::new();
    follower.receive(0, A, conflict(), &mut actions);
    assert!(!actions.contains(&Action::Committed { through: 1 }));

    follower.saved(0, 3, &mut actions);
    assert!(actions.contains(&Action::Committed { through: 1 }));
}

#[test]
fn a_save_of_a_removed_message_does_not_count_for_its_replacement() {
    let mut follower = empty_machine(1);
    let first = Append {
        batch: Some(Batch {
            term: 1,
            first: 1,
            count: 3,
        }),
        ..heartbeat()
    };
    let mut actions = Vec::new();
    follower.receive(0, A, Message::Append(first), &mut actions);
    follower.receive(0, A, conflict(), &mut actions);
    follower.saved(0, 1, &mut actions);
    assert!(!actions.contains(&Action::Committed { through: 1 }));

    follower.saved(0, 4, &mut actions);
    assert!(actions.contains(&Action::Committed { through: 1 }));
}
