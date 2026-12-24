//! A local path as an agent is shown it, with the home folder, which names the
//! user, as `~`, and the same path as it comes back. Only a shell expands `~`,
//! and an agent that quotes the path has none.
use std::path::PathBuf;

/// The path that `path` stands for: `~/evidence` is in the home folder.
pub fn home_path(path: impl Into<PathBuf>) -> PathBuf {
    let path = path.into();
    if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty())
        && let Ok(rest) = path.strip_prefix("~")
    {
        return PathBuf::from(home).join(rest);
    }
    path
}

/// `text` with the home folder of each path in it as `~`.
pub fn shown(text: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if home.len() > 1 => text.replace(&home, "~"),
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_comes_back_as_it_was_shown() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        let session = home.join("sessions/7 a");
        assert_eq!(shown(&session.display().to_string()), "~/sessions/7 a");
        assert_eq!(home_path("~/sessions/7 a"), session);
        assert_eq!(home_path("~"), home);
        for other in ["~someone/a", "/tmp/~/a", "a/~", ""] {
            assert_eq!(home_path(other), PathBuf::from(other));
        }
    }
}
