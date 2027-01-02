use std::io::{self, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use openbell_protocol::status::Status;

const AFTER_A_FAILED_ACCEPT: Duration = Duration::from_millis(100);

pub(super) fn serve(listener: TcpListener, status: Arc<Mutex<Status>>) -> io::Result<()> {
    thread::Builder::new()
        .name("status".into())
        .spawn(move || {
            for connection in listener.incoming() {
                let Ok(mut connection) = connection else {
                    thread::sleep(AFTER_A_FAILED_ACCEPT);
                    continue;
                };
                let line = status.lock().unwrap_or_else(PoisonError::into_inner).line();
                let _reader_gone = connection
                    .set_nonblocking(true)
                    .and_then(|()| connection.write_all(line.as_bytes()));
            }
        })?;
    Ok(())
}
