#![no_main]

use libfuzzer_sys::fuzz_target;
use openbell_protocol::ouch::{Decoded, Inbound};

fuzz_target!(|input: &[u8]| {
    let Ok(Decoded::Supported(message)) = Inbound::decode(input) else {
        return;
    };
    let mut encoded = Vec::new();
    message.encode(&mut encoded);
    assert_eq!(Inbound::decode(&encoded), Ok(Decoded::Supported(message)));

    let (kept, capacity): (usize, Option<usize>) = match message {
        Inbound::Enter(_) => (47, Some(28)),
        Inbound::Replace(_) => (40, None),
        Inbound::Cancel(_) => (9, None),
    };
    for at in 0..kept {
        if Some(at) != capacity {
            assert_eq!(encoded[at], input[at], "offset {at}");
        }
    }
});
