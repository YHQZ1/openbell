#![no_main]

use libfuzzer_sys::fuzz_target;
use openbell_protocol::status::Status;

fuzz_target!(|input: &[u8]| {
    if let Some(status) = Status::read(input) {
        assert_eq!(status.line().as_bytes(), input);
    }
});
