pub const LONGEST: usize = 96;

const NAMES: [&str; 3] = ["A", "B", "C"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Following,
    Leading,
    Trading,
}

impl Role {
    const ALL: [Self; 3] = [Self::Following, Self::Leading, Self::Trading];

    fn word(self) -> &'static str {
        match self {
            Self::Following => "following",
            Self::Leading => "leading",
            Self::Trading => "trading",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub machine: usize,
    pub role: Role,
    pub term: u64,
    pub saved: u64,
    pub confirmed: u64,
}

impl Status {
    #[must_use]
    pub fn name(machine: usize) -> Option<&'static str> {
        NAMES.get(machine).copied()
    }

    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "openbell 1 {} {} {} {} {}\n",
            Self::name(self.machine).unwrap_or("?"),
            self.role.word(),
            self.term,
            self.saved,
            self.confirmed
        )
    }

    #[must_use]
    pub fn read(line: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(line).ok()?;
        let mut words = text.split_ascii_whitespace().skip(2);
        let name = words.next()?;
        let role = words.next()?;
        let status = Self {
            machine: NAMES.iter().position(|&known| known == name)?,
            role: Role::ALL.into_iter().find(|known| known.word() == role)?,
            term: words.next()?.parse().ok()?,
            saved: words.next()?.parse().ok()?,
            confirmed: words.next()?.parse().ok()?,
        };
        (status.line() == text).then_some(status)
    }
}
