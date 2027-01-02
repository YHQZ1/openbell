use openbell_engine::{Command, DecodeError};

use crate::clock::Day;

const NEW_DAY: u8 = 0x01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Empty,
    NewDay(Day),
    Command(Command),
}

impl Entry {
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.is_empty() {
            return Ok(Self::Empty);
        }
        let day = match bytes {
            [NEW_DAY, number @ ..] => <[u8; 4]>::try_from(number)
                .ok()
                .and_then(|number| Day::numbered(u32::from_be_bytes(number))),
            _ => None,
        };
        match day {
            Some(day) => Ok(Self::NewDay(day)),
            None => Command::decode(bytes).map(Self::Command),
        }
    }

    pub(crate) fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::new();
        match self {
            Self::Empty => {}
            Self::NewDay(day) => {
                bytes.push(NEW_DAY);
                bytes.extend_from_slice(&day.number().to_be_bytes());
            }
            Self::Command(command) => command.encode(&mut bytes),
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_day_is_read_back_and_the_engine_cannot_read_it() {
        let day = Day::parse("20270105").unwrap();
        let bytes = Entry::NewDay(day).encode();

        assert_eq!(bytes, [1, 0x01, 0x35, 0x4C, 0x19]);
        assert_eq!(Entry::decode(&bytes), Ok(Entry::NewDay(day)));
        assert!(Command::decode(&bytes).is_err());
    }

    #[test]
    fn an_entry_with_no_bytes_is_the_leaders_empty_message() {
        assert_eq!(Entry::decode(&[]), Ok(Entry::Empty));
        assert!(Command::decode(&[]).is_err());
    }

    #[test]
    fn a_new_day_that_names_no_day_is_refused() {
        for bytes in [
            &[1][..],
            &[1, 0x01, 0x35, 0x4C],
            &[1, 0x01, 0x35, 0x4C, 0x19, 0],
            &[1, 0, 0, 0, 0],
        ] {
            assert!(Entry::decode(bytes).is_err(), "{bytes:?}");
        }
    }

    #[test]
    fn a_command_is_read_as_before() {
        let bytes = Entry::Command(Command::CloseMarket).encode();

        assert_eq!(
            Entry::decode(&bytes),
            Ok(Entry::Command(Command::CloseMarket))
        );
    }
}
