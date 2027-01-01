use openbell_raft::{Action, Append, Appended, Ballot, Batch, Id, Log, Mark, Message, Proof, Raft};

fn machine(term: u64, unsure: bool, batches: &[(u64, u64, u32)]) -> Raft {
    let mut log = Log::new(Mark::default());
    for &(term, first, count) in batches {
        assert!(log.push(Batch { term, first, count }));
    }
    let ballot = Ballot {
        term,
        vote: None,
        unsure,
    };
    Raft::new(Id::B, ballot, log, 1, 0)
}

fn receive(raft: &mut Raft, message: Message) -> Vec<Action> {
    let mut actions = Vec::new();
    raft.receive(1, Id::A, message, &mut actions);
    let mut next = 0;
    while let Some(&action) = actions.get(next) {
        if let Action::SaveBallot { ticket, .. }
        | Action::Remove { ticket, .. }
        | Action::Save { ticket, .. } = action
        {
            raft.saved(1, ticket, &mut actions);
        }
        next += 1;
    }
    actions
}

fn append(term: u64, previous: (u64, u64), batch: Option<(u64, u32)>, committed: u64) -> Append {
    Append {
        term,
        round: 1,
        previous: Mark {
            term: previous.0,
            number: previous.1,
        },
        batch: batch.map(|(term, count)| Batch {
            term,
            first: previous.1 + 1,
            count,
        }),
        committed,
        proof: None,
    }
}

fn reply(actions: &[Action]) -> Appended {
    actions
        .iter()
        .find_map(|action| match action {
            Action::Send {
                message: Message::Appended(reply),
                ..
            } => Some(*reply),
            _ => None,
        })
        .expect("the append is answered")
}

#[test]
fn a_vote_goes_only_to_a_log_at_least_as_complete_by_term_and_then_number() {
    let cases = [
        ((1, 9), false),
        ((2, 3), false),
        ((2, 4), true),
        ((3, 1), true),
    ];
    for (last, expected) in cases {
        let mut voter = machine(3, false, &[(1, 1, 3), (2, 4, 1)]);
        let request = Message::AskVote {
            term: 4,
            trial: false,
            last: Mark {
                term: last.0,
                number: last.1,
            },
            candidacy: 1,
        };
        let actions = receive(&mut voter, request);
        let granted = actions.iter().any(|action| {
            matches!(
                action,
                Action::Send {
                    message: Message::Vote { granted: true, .. },
                    ..
                }
            )
        });
        assert_eq!(granted, expected, "a log ending at {last:?}");
    }
}

#[test]
fn a_follower_removes_an_end_that_differs_from_the_leaders() {
    let mut follower = machine(1, false, &[(1, 1, 1), (1, 2, 2), (1, 4, 1)]);
    let actions = receive(
        &mut follower,
        Message::Append(append(2, (1, 1), Some((2, 1)), 0)),
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, Action::Remove { from: 2, .. })),
        "{actions:?}"
    );
    assert_eq!(reply(&actions).through, 2);
}

#[test]
fn a_follower_commits_only_what_it_was_shown_to_match() {
    let mut follower = machine(1, false, &[(1, 1, 1), (1, 2, 1), (1, 3, 1)]);
    let actions = receive(&mut follower, Message::Append(append(2, (1, 1), None, 3)));
    assert!(
        actions.contains(&Action::Committed { through: 1 }),
        "{actions:?}"
    );
}

#[test]
fn a_message_of_an_old_term_changes_nothing() {
    let mut follower = machine(3, false, &[(1, 1, 1)]);
    let actions = receive(
        &mut follower,
        Message::Append(append(2, (1, 1), Some((2, 1)), 1)),
    );
    let answer = reply(&actions);
    assert_eq!((answer.term, answer.accepted), (3, false));
    assert_eq!(actions.len(), 1, "{actions:?}");
}

#[test]
fn a_proof_counts_only_with_the_number_this_machine_sent() {
    let mut follower = machine(2, true, &[]);
    let first = receive(
        &mut follower,
        Message::Append(append(2, (0, 0), Some((2, 1)), 0)),
    );
    let nonce = reply(&first).nonce;
    let with_proof = |nonce| {
        Message::Append(Append {
            proof: Some(Proof {
                nonce,
                end: 1,
                third_is_sure: true,
            }),
            ..append(2, (2, 1), None, 0)
        })
    };

    assert!(!reply(&receive(&mut follower, with_proof(nonce ^ 1))).sure);
    assert!(reply(&receive(&mut follower, with_proof(nonce))).sure);
}
