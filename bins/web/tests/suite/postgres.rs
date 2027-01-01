use std::env;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

const USER: &str = "openbell";
const CLEAN_UP: &str =
    r#"trap "" INT TERM HUP; cat >/dev/null; "$0" -D "$1" -m immediate -w stop; rm -rf "$2""#;

struct Server {
    binaries: PathBuf,
    folder: PathBuf,
    _clean_up: Child,
}

static SERVER: OnceLock<Server> = OnceLock::new();
static DATABASES: AtomicU32 = AtomicU32::new(0);

fn has_postgres(folder: &Path) -> bool {
    folder.join("initdb").is_file() && folder.join("pg_ctl").is_file()
}

fn binaries() -> PathBuf {
    let on_the_path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let installed = [
        ("/opt/homebrew/opt", "postgresql"),
        ("/usr/local/opt", "postgresql"),
        ("/usr/lib/postgresql", ""),
    ]
    .into_iter()
    .flat_map(|(parent, prefix)| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(parent)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
            .map(|entry| entry.path().join("bin"))
            .collect();
        found.sort();
        found.reverse();
        found
    });
    installed
        .chain(on_the_path)
        .find(|folder| has_postgres(folder))
        .expect("these tests need PostgreSQL's initdb and pg_ctl, and none were found")
}

fn run(command: &mut Command) {
    let output = command
        .env("LC_ALL", "C")
        .output()
        .expect("a PostgreSQL program starts");
    assert!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn start() -> Server {
    let binaries = binaries();
    let folder = tempfile::Builder::new()
        .prefix("openbell-pg-")
        .tempdir_in("/tmp")
        .expect("a temporary folder can be made")
        .keep();
    let data = folder.join("data");
    let clean_up = Command::new("sh")
        .args(["-c", CLEAN_UP])
        .arg(binaries.join("pg_ctl"))
        .arg(&data)
        .arg(&folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("a shell starts");
    run(Command::new(binaries.join("initdb"))
        .args(["--auth=trust", "--no-sync", "--no-locale", "-E", "UTF8"])
        .args(["-U", USER, "-D"])
        .arg(&data));
    let options = format!(
        "-F -c listen_addresses='' -c max_connections=500 -k {}",
        folder.display()
    );
    let started = Command::new(binaries.join("pg_ctl"))
        .arg("-D")
        .arg(&data)
        .arg("-l")
        .arg(folder.join("log"))
        .args(["-w", "-o", &options, "start"])
        .stdout(Stdio::null())
        .env("LC_ALL", "C")
        .status()
        .expect("pg_ctl starts");
    assert!(
        started.success(),
        "PostgreSQL did not start: {}",
        std::fs::read_to_string(folder.join("log")).unwrap_or_default()
    );
    Server {
        binaries,
        folder,
        _clean_up: clean_up,
    }
}

#[derive(Clone)]
pub(crate) struct Database {
    name: String,
}

impl Database {
    pub(crate) fn new() -> Self {
        let server = SERVER.get_or_init(start);
        let name = format!("test{}", DATABASES.fetch_add(1, Ordering::SeqCst));
        run(Command::new(server.binaries.join("createdb"))
            .arg("-h")
            .arg(&server.folder)
            .args(["-U", USER, &name]));
        Self { name }
    }

    pub(crate) fn url(&self) -> String {
        let server = SERVER.get().expect("the server has started");
        format!(
            "postgres://{USER}@localhost/{}?host={}",
            self.name,
            server.folder.display()
        )
    }

    pub(crate) fn query(&self, sql: &str) -> String {
        let server = SERVER.get().expect("the server has started");
        let output = Command::new(server.binaries.join("psql"))
            .arg("-h")
            .arg(&server.folder)
            .args(["-U", USER, "-d", &self.name, "-v", "ON_ERROR_STOP=1"])
            .args(["-X", "-q", "-t", "-A", "-c", sql])
            .output()
            .expect("psql starts");
        assert!(
            output.status.success(),
            "{sql}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }
}
