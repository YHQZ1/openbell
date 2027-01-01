use openbell_raft::{Action, Append, Appended, Ballot, Batch, Id, Log, Mark, Message, Raft};

fn batch(term: u64, first: u64, count: u32) -> Batch {
    Batch { term, first, count }
}

#[test]
fn a_log_takes_only_the_batch_that_follows_its_end() {
    let mut log = Log::new(Mark {
        term: 2,
        number: 10,
    });
    assert!(!log.push(batch(2, 10, 1)), "already held");
    assert!(!log.push(batch(2, 12, 1)), "a gap");
    assert!(!log.push(batch(1, 11, 1)), "an older term");
    assert!(!log.push(batch(2, 11, 0)), "empty");
    assert!(log.push(batch(3, 11, 4)));
    assert!(log.push(batch(3, 15, 1)));
}

#[test]
fn a_follower_whose_log_starts_later_already_has_what_came_before() {
    let ballot = Ballot {
        term: 2,
        vote: None,
        unsure: false,
    };
    let start = Log::new(Mark {
        term: 2,
        number: 10,
    });
    let mut follower = Raft::new(Id::B, ballot, start, 1, 0);
    let mut actions = Vec::new();
    let append = Message::Append(Append {
        term: 2,
        round: 1,
        previous: Mark { term: 2, number: 7 },
        batch: Some(batch(2, 8, 2)),
        committed: 12,
        proof: None,
    });
    follower.receive(1, Id::A, append, &mut actions);
    assert!(
        matches!(
            actions[..],
            [Action::Send {
                to: Id::A,
                message: Message::Appended(Appended {
                    accepted: true,
                    through: 10,
                    ..
                }),
            }]
        ),
        "{actions:?}"
    );
}

#[test]
fn a_log_with_a_later_term_than_the_ballot_raises_the_term() {
    let mut log = Log::new(Mark::default());
    assert!(log.push(batch(5, 1, 1)));
    assert_eq!(Raft::new(Id::A, Ballot::LOST, log, 1, 0).term(), 5);
}
