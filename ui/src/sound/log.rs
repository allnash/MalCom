//! Keep bounded field diagnostics even when Scope was launched without a terminal.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Once};
use std::time::{SystemTime, UNIX_EPOCH};

static PATH: LazyLock<PathBuf> = LazyLock::new(|| {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("malcom-sound-test-{}.log", std::process::id()));
    }
    let env_path = |name| std::env::var_os(name).map(PathBuf::from);
    let dir = if cfg!(target_os = "macos") {
        env_path("HOME").map(|p| p.join("Library/Logs/MalCom Scope"))
    } else if cfg!(windows) {
        env_path("LOCALAPPDATA").map(|p| p.join("MalCom Scope/Logs"))
    } else {
        env_path("XDG_STATE_HOME")
            .or_else(|| env_path("HOME").map(|p| p.join(".local/state")))
            .map(|p| p.join("malcom-scope"))
    };
    dir.unwrap_or_else(|| std::env::temp_dir().join("MalCom Scope"))
        .join("sound-link.log")
});

pub(super) fn path() -> &'static Path {
    &PATH
}

fn append(path: &Path, line: &str) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    if fs::metadata(path).is_ok_and(|m| m.len() >= 512 * 1024) {
        fs::rename(path, path.with_extension("previous.log"))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    writeln!(file, "{ms} pid={} {line}", std::process::id())
}

pub(super) fn write(line: &str) {
    if let Err(error) = append(path(), line) {
        static WARN: Once = Once::new();
        WARN.call_once(|| {
            eprintln!(
                "Could not save sound diagnostics to {}: {error}",
                path().display()
            )
        });
    }
}
