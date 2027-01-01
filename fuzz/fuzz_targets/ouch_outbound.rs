#![no_main]

use libfuzzer_sys::fuzz_target;
use openbell_protocol::ouch::Outbound;

fuzz_target!(|input: &[u8]| {
    let Ok(message) = Outbound::decode(input) else {
        return;
    };
    let mut encoded = Vec::new();
    message.encode(&mut encoded);
    assert_eq!(Outbound::decode(&encoded), Ok(message));

    let (kept, fixed): (usize, &[usize]) = match message {
        Outbound::SystemEvent { .. } => (10, &[]),
        Outbound::Accepted { .. } => (62, &[35, 44, 45, 46]),
        Outbound::Replaced { .. } => (66, &[39, 48, 49, 50]),
        Outbound::Canceled { .. } => (18, &[]),
        Outbound::AiqCanceled { .. } => (32, &[30, 31]),
        Outbound::Executed { .. } => (34, &[]),
        Outbound::Rejected { .. } => (29, &[]),
    };
    for at in 0..kept {
        if !fixed.contains(&at) {
            assert_eq!(encoded[at], input[at], "offset {at}");
        }
    }
});
