#![no_main]

use libfuzzer_sys::fuzz_target;
use openbell_exchange::peer::Frame;

fuzz_target!(|data: &[u8]| {
    if let Ok(frame) = Frame::decode(data) {
        let mut encoded = Vec::new();
        frame.encode(&mut encoded);
        assert_eq!(&encoded[4..], data);
    }
});
