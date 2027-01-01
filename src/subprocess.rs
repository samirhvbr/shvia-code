//! Processes started by Anna get only the environment they need for ordinary development work, and the ones that it starts by itself
//! are never the project's.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const INHERITED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_ADDRESS",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_IDENTIFICATION",
    "LC_MEASUREMENT",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NAME",
    "LC_NUMERIC",
    "LC_PAPER",
    "LC_TELEPHONE",
    "LC_TIME",
    "TZ",
    "TMPDIR",
    "TMP",
    "TEMP",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "USERPROFILE",
    "USERNAME",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "SystemRoot",
    "windir",
    "COMSPEC",
    "PATHEXT",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "GOROOT",
    "JAVA_HOME",
    "SDKROOT",
    "DEVELOPER_DIR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "GIT_SSL_CAINFO",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "NO_PROXY",
    "no_proxy",
];

const PROXIES: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

/// A credential-free origin keeps the Workspace's egress proxy in use. Drop embedded
/// authentication and URL suffixes before the value can appear in shell or hook output.
fn proxy_origin(value: &str) -> Option<String> {
    let url = if value.contains("://") {
        reqwest::Url::parse(value).ok()?
    } else {
        reqwest::Url::parse(&format!("http://{value}")).ok()?
    };
    if !matches!(
        url.scheme(),
        "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
    ) {
        return None;
    }
    let host = url.host_str()?;
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Some(format!("{}://{host}{port}", url.scheme()))
}

/// The folders of the project, and any other that a command nobody approved can write to.
static DO_PROJETO: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Called once, at start-up. `anna` starts some programs with nobody asked: `git` before every command, `kill` at the time limit. None of
/// them comes from here: `PATH_add node_modules/.bin` is a habit, and the `git` that an isolated command left there ran outside, called
/// by the next one (measured on 30/12/2026).
pub fn iniciar(raiz: &Path, grava: &[PathBuf]) {
    let grava = grava.iter().filter_map(|p| p.canonicalize().ok());
    let _ = DO_PROJETO.set(pastas_do_projeto(raiz).into_iter().chain(grava).collect());
}

/// The repository, and what it is inside of: `anna` can be in a submodule, or in a worktree that is kept in the repository. Of a worktree
/// somewhere else, the main one too. The home folder is not a project, even when it is a repository.
fn pastas_do_projeto(raiz: &Path) -> Vec<PathBuf> {
    let casa = directories::BaseDirs::new().and_then(|b| b.home_dir().canonicalize().ok());
    let inteiro = |p: &Path| {
        let p = p.canonicalize().unwrap_or_else(|_| p.into());
        let acima = p.ancestors().take_while(|a| Some(*a) != casa.as_deref() && a.parent().is_some());
        acima.filter(|a| a.join(".git").exists()).last().unwrap_or(&p).to_path_buf()
    };
    // `gitdir: /x/repository/.git/worktrees/name`
    let ponteiro = std::fs::read_to_string(raiz.join(".git")).unwrap_or_default();
    let principal = ponteiro.trim_start_matches("gitdir: ").split_once("/.git/worktrees/").map(|(r, _)| inteiro(Path::new(r)));
    [inteiro(raiz)].into_iter().chain(principal).collect()
}

fn do_projeto(p: &Path) -> bool {
    DO_PROJETO.get().is_some_and(|pastas| pastas.iter().any(|d| p.starts_with(d)))
}

/// The PATH without the project. An empty or a relative entry is the folder that `anna` runs in.
fn path_proprio() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    env::split_paths(&path).filter(|d| d.is_absolute() && d.canonicalize().is_ok_and(|r| !do_projeto(&r))).collect()
}

/// Where a program is, for `anna` to start by itself. A link is followed before the check.
#[cfg(unix)]
pub fn programa(nome: impl AsRef<Path>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let serve = |p: &PathBuf| {
        let Ok(real) = p.canonicalize() else { return false };
        !do_projeto(&real) && real.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    path_proprio().into_iter().map(|d| d.join(&nome)).find(serve)
}

fn novo(program: &OsStr) -> Command {
    #[cfg(unix)]
    if !program.as_encoded_bytes().contains(&b'/') {
        use std::os::unix::process::CommandExt;
        // Not found is an error for the caller, and never a second search in the whole PATH.
        let mut child = Command::new(programa(program).unwrap_or_else(|| Path::new("/nonexistent").join(program)));
        child.arg0(program); // `sh` puts it in what it prints, and BusyBox looks at it to know what it is
        return child;
    }
    Command::new(program)
}

/// A program that `anna` starts by itself. It looks for its own helpers in the PATH, as `git` does for `git-lfs`, so that has no folder of
/// the project either.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut child = da_pessoa(program);
    child.env("PATH", env::join_paths(path_proprio()).unwrap_or_else(|_| OsString::new()));
    child
}

/// The same program, with the person's PATH: for what the person approved, and for the code of the project, which runs isolated.
pub fn da_pessoa(program: impl AsRef<OsStr>) -> Command {
    let mut child = novo(program.as_ref());
    child.env_clear();
    // Start empty so new provider secrets and custom credentials are excluded by default.
    child.envs(
        INHERITED
            .iter()
            .filter_map(|&name| env::var_os(name).map(|value| (name, value))),
    );
    child.envs(PROXIES.iter().filter_map(|&name| {
        env::var(name)
            .ok()
            .and_then(|value| proxy_origin(&value))
            .map(|origin| (name, origin))
    }));
    child
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_project_is_the_whole_repository_around_it() {
        let base = env::temp_dir().join(format!("anna-repositorio-{}", std::process::id()));
        for pasta in ["repo/.git", "repo/modulo", "arvore", "solta"] {
            std::fs::create_dir_all(base.join(pasta)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        std::fs::write(base.join("repo/modulo/.git"), "gitdir: ../.git/modules/modulo\n").unwrap();
        std::fs::write(base.join("arvore/.git"), format!("gitdir: {}/repo/.git/worktrees/arvore\n", base.display())).unwrap();
        let de = |p: &str| pastas_do_projeto(&base.join(p)).iter().map(|d| d.strip_prefix(&base).unwrap().display().to_string()).collect::<Vec<_>>();
        assert_eq!((de("repo"), de("repo/modulo")), (vec!["repo".into()], vec!["repo".into()]));
        assert_eq!((de("arvore"), de("solta")), (vec!["arvore".into(), "repo".into()], vec!["solta".into()]));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
