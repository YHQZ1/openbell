use std::io::{self, Read};

pub struct FrameReader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R: Read> FrameReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buf: vec![0; usize::from(u16::MAX)],
        }
    }

    pub fn next_frame(&mut self) -> io::Result<Option<&[u8]>> {
        let mut len = [0; 2];
        loop {
            match self.inner.read(&mut len[..1]) {
                Ok(0) => return Ok(None),
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        self.inner.read_exact(&mut len[1..])?;
        let frame = &mut self.buf[..usize::from(u16::from_be_bytes(len))];
        self.inner.read_exact(frame)?;
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_frames_then_ends_cleanly() {
        let mut r = FrameReader::new(&[0, 2, b'h', b'i', 0, 0, 0, 1, b'!'][..]);
        assert_eq!(r.next_frame().unwrap(), Some(&b"hi"[..]));
        assert_eq!(r.next_frame().unwrap(), Some(&b""[..]));
        assert_eq!(r.next_frame().unwrap(), Some(&b"!"[..]));
        assert_eq!(r.next_frame().unwrap(), None);
    }

    #[test]
    fn a_cut_off_frame_is_an_error() {
        for input in [&[0][..], &[0, 3, b'a'][..]] {
            let err = FrameReader::new(input).next_frame().unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        }
    }
}
