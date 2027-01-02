use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;

use crate::load::LoadError;

pub struct Exchange {
    process: Child,
    pub orders: SocketAddr,
    pub feed: SocketAddr,
    pub day: u32,
    pub log: PathBuf,
}

impl Drop for Exchange {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Exchange {
    pub fn start(
        program: &Path,
        config: &Path,
        logs: &Path,
        ports: (u16, u16),
        now: Option<&str>,
        more: &[String],
    ) -> Result<Self, LoadError> {
        let mut process = Command::new(program)
            .arg("--config")
            .arg(config)
            .arg("--logs")
            .arg(logs)
            .args(["--port", &ports.0.to_string()])
            .args(["--feed-port", &ports.1.to_string()])
            .args(["--door-port", "0"])
            .args(now.into_iter().flat_map(|now| ["--now", now]))
            .args(more)
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| LoadError(format!("cannot start {}: {error}", program.display())))?;
        let output = process.stdout.take();
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut exchange = Self {
            process,
            orders: nowhere,
            feed: nowhere,
            day: 0,
            log: PathBuf::new(),
        };
        let failed = || LoadError("the exchange did not start".into());
        let mut lines = BufReader::new(output.ok_or_else(failed)?).lines();
        for line in lines.by_ref() {
            let line = line?;
            if let Some(address) = line.strip_prefix("orders on ") {
                exchange.orders = address.parse().map_err(|_| failed())?;
            } else if let Some(address) = line.strip_prefix("feed on ") {
                exchange.feed = address.parse().map_err(|_| failed())?;
            } else if let Some(day) = line.strip_prefix("session OB") {
                exchange.day = day.parse().map_err(|_| failed())?;
                exchange.log = logs.join(format!("{day}.log"));
                thread::spawn(move || lines.for_each(drop));
                return Ok(exchange);
            }
        }
        Err(failed())
    }

    pub fn stop(&mut self) {
        let _gone = self.process.kill();
        let _status = self.process.wait();
    }
}
