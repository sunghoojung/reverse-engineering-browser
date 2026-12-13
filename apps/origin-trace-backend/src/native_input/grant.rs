//! Which program macOS holds responsible for this process, so a refusal
//! names the one to grant Accessibility or Screen Recording.

/// The app macOS asks about for a permission: the process it holds
/// responsible for this one, such as Origin Trace, T3 Code, a terminal or an
/// agent's own runtime, named by its application bundle, or by its path
/// (home as `~`) when it is not in one. The lookup is a libsystem call
/// loaded at run time. Without it the outermost application bundle among
/// this process's ancestors stands in, which an interpreter inside another
/// bundle (Xcode's `python3`) can mislead, so that answer is marked as a
/// guess.
pub fn responsible_app() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let path_of = |pid: i32| {
            let mut path = [0u8; 4096];
            let length =
                unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
            (length > 0).then(|| String::from_utf8_lossy(&path[..length as usize]).into_owned())
        };
        let bundle = |path: &str| {
            path.find(".app/")
                .map(|end| {
                    path[..end]
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                })
                .filter(|name| !name.is_empty())
        };
        type Responsible = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
        let symbol = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_get_pid_responsible_for_pid".as_ptr(),
            )
        };
        if !symbol.is_null() {
            // SAFETY: the libsystem symbol has this signature on every macOS
            // that exports it.
            let lookup: Responsible = unsafe { std::mem::transmute(symbol) };
            let pid = unsafe { lookup(std::process::id() as i32) };
            if pid > 0
                && let Some(path) = path_of(pid)
            {
                return Some(
                    bundle(&path).unwrap_or_else(|| match std::env::var("HOME") {
                        Ok(home) if !home.is_empty() && path.starts_with(&format!("{home}/")) => {
                            format!("~{}", &path[home.len()..])
                        }
                        _ => path,
                    }),
                );
            }
        }
        let mut pid = std::process::id() as i32;
        let mut found = None;
        for _ in 0..64 {
            if pid <= 1 {
                break;
            }
            if let Some(name) = path_of(pid).as_deref().and_then(bundle) {
                found = Some(name);
            }
            let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
            let read = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    (&mut info as *mut libc::proc_bsdinfo).cast(),
                    size,
                )
            };
            if read != size {
                break;
            }
            pid = info.pbi_ppid as i32;
        }
        found.map(|name| format!("probably {name}"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// The parenthetical that names the app to grant, or nothing. A program
/// outside an app bundle is not offered in the list and is added with +.
pub(crate) fn grant_subject() -> String {
    match responsible_app() {
        Some(path) if path.starts_with(['/', '~']) => {
            format!(" ({path}, a program outside an app bundle: add it with the + button)")
        }
        Some(app) => format!(" ({app})"),
        None => String::new(),
    }
}
