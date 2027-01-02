use openbell_protocol::status::{LONGEST, Role, Status};

const STATUS: Status = Status {
    machine: 1,
    role: Role::Trading,
    term: 5,
    saved: 1_234,
    confirmed: 1_230,
};

#[test]
fn a_status_is_one_line() {
    assert_eq!(STATUS.line(), "openbell 1 B trading 5 1234 1230\n");
}

#[test]
fn every_machine_and_role_is_read_back() {
    for machine in 0..3 {
        for role in [Role::Following, Role::Leading, Role::Trading] {
            let status = Status {
                machine,
                role,
                ..STATUS
            };
            assert_eq!(Status::read(status.line().as_bytes()), Some(status));
        }
    }
}

#[test]
fn the_largest_numbers_fit_in_the_longest_line() {
    let status = Status {
        role: Role::Following,
        term: u64::MAX,
        saved: u64::MAX,
        confirmed: u64::MAX,
        ..STATUS
    };
    assert!(status.line().len() <= LONGEST);
    assert_eq!(Status::read(status.line().as_bytes()), Some(status));
}

#[test]
fn anything_but_a_whole_line_of_this_version_is_refused() {
    for line in [
        "",
        "\n",
        "openbell 1 B trading 5 1234 1230",
        "openbell 1 B trading 5 1234 12",
        "openbell 2 B trading 5 1234 1230\n",
        "nonsense 1 B trading 5 1234 1230\n",
        "openbell 1 D trading 5 1234 1230\n",
        "openbell 1 B dead 5 1234 1230\n",
        "openbell 1 B trading +5 1234 1230\n",
        "openbell 1 B trading 05 1234 1230\n",
        "openbell 1 B trading 5 1234\n",
        "openbell 1 B trading 5 1234 1230 7\n",
        "openbell 1 B trading 5 1234 1230\nmore",
        "openbell 1  B trading 5 1234 1230\n",
        "openbell 1 B trading 18446744073709551616 1234 1230\n",
        "HTTP/1.1 400 Bad Request\r\n",
    ] {
        assert_eq!(Status::read(line.as_bytes()), None, "{line:?}");
    }
    assert_eq!(Status::read(b"openbell 1 B trading \xff\n"), None);
}
