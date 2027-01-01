//! A command that runs without anybody approving it runs isolated from the person's files (0.18.0, ADR-007). Linux, through
//! bubblewrap; elsewhere, and without it, everything runs as before.
//!
//! `make test`, `npm test` and `cargo test` run on their own, and they run whatever the project says. Measured on 29/12/2026 with
//! `anna` 0.17.0 and a made-up project: with no card, a test read a secret outside the project, wrote outside it, planted a git
//! hook and a task of the editor, and sent the secret over the network. Inside this it has only what the project needs:
//!
//! - **The person's files are out of sight.** The home folder is an empty one that lasts for the command, with the development
//!   tools of the real one, read-only (`FERRAMENTAS`). Other projects, other disks, keys and logins are not there.
//! - **Writes** stay in the project, in a `/tmp` of the repository's own and where the person's config says. In the project, not in
//!   `.git`, in the files that run code later (`guard::roda_depois`) nor in the ones that instruct an agent.
//! - **No way to the person's session.** Read-only files alone are not enough: `systemd-run --user`, a tmux server or Docker run a
//!   command outside for whoever can reach their sockets (measured). Those of `/run` are covered, and `/tmp` is another one.
//!
//! What it is not: the network stays open, so what a command can read it can send, the project's own `.env` included, and an X11
//! desktop still answers it, through an abstract socket (measured). What is outside the home folder stays readable. The project
//! stays writable, so what is left there can run when somebody runs the project. It is a limit on files, not a boundary against
//! code written to get out.
//!
//! The shape follows anthropics/sandbox-runtime (`linux-sandbox-utils.ts`, Apache-2.0).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

/// The person's settings: `sandbox`, `sandbox_read` and `sandbox_write` in the config, `SHVIA_SANDBOX=off` in the environment. Never
/// read from the project, which is what is being isolated.
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct Ajuste {
    pub desligado: bool,
    /// Folders of the home a command may also read (a library next to the project, a tool in an unusual place).
    pub le: Vec<PathBuf>,
    /// Folders outside the project a command may write to (a shared build folder, a compiler cache).
    pub grava: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Estado {
    Ativo,
    Desligado,
    /// The reason, for the person.
    Indisponivel(String),
    /// macOS and Windows, for now.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    SemSuporte,
}

static INICIO: OnceLock<(Ajuste, PathBuf)> = OnceLock::new();
static ESTADO: OnceLock<Estado> = OnceLock::new();
/// Command lines the person let run outside, until `anna` exits. A suite that needs Docker would otherwise ask at every run, and a
/// question that always comes is one that nobody reads.
static LIBERADAS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Called once, at start-up. A process that never calls it (the unit tests) isolates nothing.
pub fn iniciar(ajuste: Ajuste, raiz: &Path) {
    crate::subprocess::iniciar(raiz, &ajuste.grava);
    let _ = INICIO.set((ajuste, raiz.to_path_buf()));
}

/// Tried once, with the project's own isolation: a kernel or a distribution may refuse what bubblewrap needs.
pub fn estado() -> &'static Estado {
    ESTADO.get_or_init(|| match INICIO.get() {
        None => Estado::Desligado,
        Some((ajuste, _)) if ajuste.desligado => Estado::Desligado,
        #[cfg(target_os = "linux")]
        Some((ajuste, raiz)) => linux::experimentar(ajuste, raiz),
        #[cfg(not(target_os = "linux"))]
        Some(_) => Estado::SemSuporte,
    })
}

pub fn ativo() -> bool {
    *estado() == Estado::Ativo
}

/// Does this line, of the automatic list, run isolated?
pub fn isola(linha: &str) -> bool {
    ativo() && !LIBERADAS.lock().is_ok_and(|l| l.contains(linha))
}

/// The person said yes to this line running outside.
pub fn liberar(linha: &str) {
    if let Ok(mut l) = LIBERADAS.lock() {
        l.insert(linha.to_string());
    }
}

/// One command's isolation, dropped after the command.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct Jaula {
    programa: PathBuf,
    args: Vec<std::ffi::OsString>,
    roda_codigo: bool,
    #[cfg(target_os = "linux")]
    fim: crate::fim::Fim,
    /// Out of sight, except for `visiveis`.
    escondidas: Vec<PathBuf>,
    visiveis: Vec<PathBuf>,
}

impl Jaula {
    /// `sh -c <linha>`, inside. Once.
    pub fn comando(&mut self, linha: &str) -> Command {
        // A command that only reads runs the system's `ls`, and not one that the project has: this one is not held back from as much.
        let novo = if self.roda_codigo { crate::subprocess::da_pessoa } else { crate::subprocess::command };
        let mut c = novo(&self.programa);
        // The temporary folder is the one mounted on /tmp.
        for v in ["TMPDIR", "TMP", "TEMP"] {
            c.env_remove(v);
        }
        // The home folder does not last, and this `/tmp` does. Without a cache that does, Go rebuilds everything, npm downloads again, and
        // it asks the network for its own latest version at every run.
        c.env("GOCACHE", "/tmp/go-build").env("npm_config_cache", "/tmp/npm").env("npm_config_update_notifier", "false");
        #[cfg(target_os = "linux")]
        self.fim.acompanhar(&mut c);
        c.args(&self.args).args(["sh", "-c", linha]);
        c
    }

    /// Ends what the command left running in there, which may still hold its output open.
    pub fn encerrar(&mut self) {
        #[cfg(target_os = "linux")]
        self.fim.esvaziar();
    }

    /// Did the isolation make this command fail? Only a guess, from what it printed.
    pub fn pode_ter_barrado(&self, saida: &str) -> bool {
        const SINAIS: &[&str] = &[
            // A write in `.git`, in a protected name or outside the project; the last two are that name replaced by a rename.
            "Read-only file system", "Sistema de arquivos somente para leitura", "EROFS",
            "Device or resource busy", "Dispositivo ou recurso está ocupado",
            "docker.sock", "Cannot connect to the Docker daemon",
            "Failed to connect to bus", "Failed to connect to user scope bus",
            // No keys and no logins. In here ssh also sees its own system files as somebody else's.
            "Could not read from remote repository", "Host key verification failed", "Permission denied (publickey",
            "Bad owner or permissions on /etc/ssh", "gh auth login", "ENEEDAUTH",
            // Chromium wants a sandbox of its own, which does not open inside another.
            "No usable sandbox", "sandboxing failed",
            "bwrap: ",
        ];
        SINAIS.iter().any(|s| saida.contains(s)) || self.cita_escondido(saida)
    }

    /// Does it name a file that is there, but not in here? `failed to read /home/x/lib/Cargo.toml: No such file or directory`.
    fn cita_escondido(&self, saida: &str) -> bool {
        self.escondidas.iter().filter_map(|e| e.to_str()).any(|e| {
            saida.match_indices(&format!("{e}/")).take(200).any(|(i, _)| {
                let fim = |c: char| c.is_whitespace() || "'\"`:;,()[]<>".contains(c);
                let p = Path::new(saida[i..].split(fim).next().unwrap_or_default());
                p.exists() && !self.visiveis.iter().any(|v| p.starts_with(v) || v.starts_with(p))
            })
        })
    }
}

/// The isolation for one command in this project. An error is not a reason to run without it. `roda_codigo`: the command runs code
/// of the project, and does not only read.
pub fn jaula(raiz: &Path, roda_codigo: bool) -> Result<Jaula, String> {
    #[cfg(target_os = "linux")]
    if let Some((ajuste, _)) = INICIO.get() {
        return linux::montar(ajuste, raiz, roda_codigo);
    }
    let _ = (raiz, roda_codigo);
    Err("não há isolamento aqui".into())
}

/// What the model gets with that failure, so that it does not go around in circles.
pub const DICA: &str = "[isolado] Este comando roda sem ninguém aprovar, por isso só grava no projeto e em um /tmp à parte, não altera \
     o .git e não vê a pasta pessoal (só as ferramentas de desenvolvimento), outros projetos, o Docker nem a sessão do desktop. Se foi \
     isso que o fez falhar, ou demorar (na primeira vez esse /tmp está vazio, sem os caches), repita com outside_sandbox=true e diga em \
     why o motivo: a pessoa decide.";

#[cfg(target_os = "linux")]
mod linux {
    use super::{Ajuste, Estado, Jaula};
    use crate::fim::{nossa, vazia, Fim};
    use crate::{guard, subprocess, tools::eh_arquivo_de_instrucao};
    use std::collections::BTreeSet;
    use std::ffi::{OsStr, OsString};
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::path::{Component, Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// What builds and tests run with, in the home folder. The rest of it is out of sight: a list of what to hide would have to know
    /// every place where somebody keeps a key, and one real home had more than ten that no list has (29/12/2026).
    ///
    /// A name here is a program, or something it fetched before, and never a folder that also keeps a login: `.cargo/registry` and
    /// not `.cargo`, which has `credentials.toml`; `.local/share/uv/tools` and not `uv`, which has `credentials`. A configuration file
    /// comes in only without a password in it (`tem_senha`), and the folders of the `PATH` by themselves.
    const FERRAMENTAS: &[&str] = &[
        ".gitconfig", ".gitignore", ".gitignore_global", ".gitattributes", ".config/git/config", ".config/git/ignore", ".config/git/attributes",
        ".cargo/bin", ".cargo/env", ".cargo/config", ".cargo/config.toml", ".cargo/registry", ".cargo/git", ".rustup",
        ".nvm", ".fnm", ".local/share/fnm", ".volta", ".nodenv", ".npm-global", ".local/share/pnpm", ".config/yarn/global", ".yarn", ".bun", ".deno",
        ".cache/node", ".cache/deno", ".cache/electron", ".cache/ms-playwright", ".cache/puppeteer", ".cache/Cypress",
        ".pyenv", ".venv", ".virtualenvs", ".local/lib", ".local/pipx", ".local/share/pipx", ".local/share/uv/python", ".local/share/uv/tools",
        ".local/share/virtualenv", ".local/share/virtualenvs", ".local/share/pypoetry", ".cache/pypoetry/virtualenvs",
        "miniconda3", "anaconda3", "miniforge3", ".cache/huggingface/hub", ".cache/torch",
        ".rbenv", ".rvm", ".gem/ruby", ".local/share/gem/ruby", ".composer/vendor", ".config/composer/vendor", ".phpenv",
        "go/bin", "go/pkg/mod", "sdk", ".goenv", ".sdkman/candidates", ".jenv", ".jdks",
        ".dotnet/dotnet", ".dotnet/host", ".dotnet/packs", ".dotnet/sdk", ".dotnet/shared", ".dotnet/tools",
        "flutter", ".pub-cache/bin", ".pub-cache/git", ".pub-cache/global_packages", ".pub-cache/hosted",
        ".asdf", ".tool-versions", ".local/share/mise", ".local/state/mise/trusted-configs", ".proto", ".elan",
        ".ghcup", ".cabal/bin", ".cabal/packages", ".cabal/store", ".stack/programs", ".stack/snapshots", ".opam/default",
        ".juliaup", ".julia/artifacts", ".julia/juliaup", ".julia/packages", ".mix/archives", ".mix/elixir",
        ".foundry/bin", ".foundry/versions", ".nimble/bin", ".nimble/pkgs", ".nimble/pkgs2",
        ".fonts", ".local/share/fonts", ".config/fontconfig",
    ];

    /// The same, where the environment that the command inherits puts them.
    const VARIAVEIS: &[&str] = &[
        "RUSTUP_HOME", "GOROOT", "JAVA_HOME", "SSL_CERT_FILE", "SSL_CERT_DIR", "CURL_CA_BUNDLE", "REQUESTS_CA_BUNDLE", "NODE_EXTRA_CA_CERTS",
        "GIT_SSL_CAINFO",
    ];

    /// What in `/run` runs commands for whoever reaches it, or opens the person's session and disks. `systemd/resolve` comes back
    /// below: the name resolution of many distributions goes through it.
    const PORTAS: &[&str] = &[
        "user", "systemd", "dbus", "docker.sock", "docker", "containerd", "podman", "crio", "buildkit", "libvirt", "lxd", "lxc", "incus",
        "multipass_socket", "php", "screen", "tmux", "snapd.socket", "snapd-snap.socket", "gdm", "gdm3", "lightdm", "sddm", "host", "WSL",
        "media", "mount", "secrets", "credentials",
    ];

    /// Out of sight with the home folder: other disks, what programs leave in `/var/tmp`, and the same kind of door outside `/run`.
    const OUTRAS: &[&str] = &["/mnt", "/media", "/var/tmp", "/var/snap", "/var/lib/lxd", "/var/lib/incus"];

    /// In a `/dev` of its own the graphics card and the virtual machines are missing, and a test that uses them would change its
    /// result without a word.
    const DISPOSITIVOS: &[&str] = &["dri", "kfd", "kvm", "nvidia"];

    /// Folders that run code later. While a command that could make them runs, an empty one holds the place of each that is missing.
    const PASTAS_QUE_RODAM_DEPOIS: &[&str] = &[".git", ".vscode", ".idea", ".claude", ".cursor", ".codex", ".gemini"];

    /// `--disable-userns` came in bubblewrap 0.8. Without it a program can make a namespace of its own and undo mounts there.
    static SEM_USERNS_NOVO: AtomicBool = AtomicBool::new(true);

    pub fn experimentar(ajuste: &Ajuste, raiz: &Path) -> Estado {
        let mut motivo = String::new();
        // Twice, or one stumble leaves the whole session without that option: bubblewrap fails when a disk of the machine goes away while it
        // starts, and Docker takes one away with each container (1 in 5,000 starts, measured).
        for sem_novo in [true, true, false] {
            SEM_USERNS_NOVO.store(sem_novo, Ordering::Relaxed);
            let saida = match montar(ajuste, raiz, false) {
                Ok(mut j) => j.comando("true").current_dir("/").output(),
                Err(e) => return Estado::Indisponivel(e),
            };
            match saida {
                Ok(o) if o.status.success() => return Estado::Ativo,
                Ok(o) if motivo.is_empty() => motivo = String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("bwrap falhou").into(),
                Ok(_) => {}
                Err(e) => return Estado::Indisponivel(format!("não consegui rodar o bubblewrap: {e}")),
            }
        }
        Estado::Indisponivel(motivo)
    }

    fn uid() -> u32 {
        std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX)
    }

    /// A folder only this user can open: another account could have made it first, or put a link there.
    fn pasta_privada(p: &Path) -> Result<(), String> {
        let _ = std::fs::DirBuilder::new().mode(0o700).create(p);
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() && m.uid() == uid() && m.mode() & 0o077 == 0 => Ok(()),
            _ => Err(format!("{} não é uma pasta só sua", p.display())),
        }
    }

    /// The `/tmp` of a repository, kept between commands and shared by its worktrees: a suite that caches there took 7 times longer
    /// with an empty one, and the time limit can stop it before the cache is ready.
    fn tmp_de(repositorio: &Path) -> Result<PathBuf, String> {
        let mut h = DefaultHasher::new();
        repositorio.hash(&mut h);
        let base = std::env::temp_dir().join(format!("anna-{}", uid()));
        pasta_privada(&base)?;
        let p = base.join(format!("{:016x}", h.finish()));
        pasta_privada(&p)?;
        Ok(p)
    }

    /// `url."https://x:TOKEN@host/".insteadOf` in `.gitconfig` is a usual way to reach private repositories. A file that cannot be read
    /// may have one, and a name in Latin-1 (`José`) is not a reason to not look.
    fn tem_senha(configuracao: &Path) -> bool {
        if configuracao.is_dir() {
            return false;
        }
        let Ok(t) = std::fs::read(configuracao) else { return true };
        let t = String::from_utf8_lossy(&t).to_lowercase();
        let no_endereco = |esquema: &str| t.split(esquema).skip(1).any(|r| r.split(['/', '"', ' ', '\n']).next().is_some_and(|h| h.contains('@')));
        ["token", "pass", "secret", "extraheader"].iter().any(|s| t.contains(s)) || ["http://", "https://"].into_iter().any(no_endereco)
    }

    /// The person's folders: (what goes out of sight, what of it stays visible, read-only).
    fn da_pessoa(ajuste: &Ajuste) -> Result<(Vec<PathBuf>, BTreeSet<PathBuf>), String> {
        let base = directories::BaseDirs::new().ok_or("não achei a pasta pessoal")?;
        let casa = base.home_dir().canonicalize().map_err(|e| format!("não achei a pasta pessoal: {e}"))?;
        // bubblewrap follows no link in the place of a mount, so everything is named from the real home.
        let real = |p: &Path| p.strip_prefix(base.home_dir()).map(|r| casa.join(r)).unwrap_or_else(|_| p.to_path_buf());
        let var = |v: &str| std::env::var_os(v).map(PathBuf::from).filter(|p| p.is_absolute());

        let xdg = [(".config", base.config_dir()), (".local/share", base.data_dir()), (".cache", base.cache_dir())];
        let mut escondidas: Vec<PathBuf> = OUTRAS.iter().map(PathBuf::from).chain([casa.clone()]).collect();
        escondidas.extend(xdg.iter().map(|(_, d)| d.to_path_buf()).chain(base.state_dir().map(Path::to_path_buf)).map(|d| real(&d)));
        escondidas.retain(|p| p.is_dir());
        escondidas.sort();
        escondidas.dedup_by(|b, a| b.starts_with(a));

        let movidas = [(".cargo", var("CARGO_HOME")), ("go", var("GOPATH"))].into_iter().filter_map(|(n, p)| Some((n, p?)));
        let lugares: Vec<(&str, PathBuf)> = xdg.iter().map(|(n, d)| (*n, d.to_path_buf())).chain(movidas).collect();
        let lugar = |nome: &&str| {
            let movido = lugares.iter().find_map(|(n, d)| Some(d.join(Path::new(nome).strip_prefix(n).ok()?)));
            movido.unwrap_or_else(|| base.home_dir().join(nome))
        };
        let no_path = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>();
        let visiveis = FERRAMENTAS.iter().map(lugar).filter(|p| !tem_senha(p)).chain(VARIAVEIS.iter().filter_map(|v| var(v))).chain(no_path).chain(ajuste.le.clone());
        let visiveis = visiveis.map(|p| real(&p)).filter(|p| p.exists() && escondidas.iter().any(|e| p.starts_with(e) && p != e)).collect();
        Ok((escondidas, visiveis))
    }

    /// What in the project the command may not change: (what is there, the folders that are missing).
    ///
    /// The whole `.git`, and not only its hooks and config: a `.git/commondir`, or a repository of the command's own put in the index,
    /// makes the person's next `git status` run its code just the same (measured). Nothing that runs with no card writes there.
    fn protegidos(raiz: &Path, ganchos: Option<PathBuf>, roda_codigo: bool) -> (BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
        let no_topo = std::fs::read_dir(raiz).into_iter().flatten().flatten().filter(|e| {
            let nome = e.file_name().to_string_lossy().into_owned();
            eh_arquivo_de_instrucao(&e.path()) || guard::nome_roda_depois(&if e.path().is_dir() { format!("{nome}/x") } else { nome })
        });
        let mut nomes: Vec<PathBuf> = no_topo.map(|e| e.path()).chain(PASTAS_QUE_RODAM_DEPOIS.iter().map(|n| raiz.join(n))).collect();
        if roda_codigo {
            nomes.extend(ganchos);
            nomes.extend(submodulos(raiz));
        }
        let (mut ha, mut faltam) = (BTreeSet::new(), BTreeSet::new());
        for p in nomes {
            // The highest one missing: whoever makes that one makes the rest. One that another `anna` put there is missing too.
            match p.ancestors().take_while(|a| a.symlink_metadata().is_err() || nossa(a)).last() {
                Some(a) => drop(faltam.insert(a.to_path_buf())),
                None => ha.extend(p.canonicalize().ok()),
            }
        }
        let no_projeto = |p: &PathBuf| p.starts_with(raiz) && p != raiz && !p.components().any(|c| c == Component::ParentDir);
        ha.retain(no_projeto);
        // A reading tool makes no folder, and the empty ones would show in what it reads.
        faltam.retain(|p| roda_codigo && no_projeto(p));
        (ha, faltam)
    }

    /// The `.git` of each repository inside this one: `git status` goes into them, and runs what their config says (measured). One
    /// that was not fetched has no `.git`, and an empty one there breaks `git status`: its folder is what stays as it is.
    fn submodulos(raiz: &Path) -> Vec<PathBuf> {
        let o = subprocess::command("git").current_dir(raiz).args(["ls-files", "--stage", "-z"]).output();
        let lista = o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let pastas = lista.split('\0').filter(|l| l.starts_with("160000 ")).filter_map(|l| Some(raiz.join(l.split_once('\t')?.1)));
        pastas.map(|p| Some(p.join(".git")).filter(|g| g.exists()).unwrap_or(p)).collect()
    }

    /// What git says of the project: where it looks for the hooks, `core.hooksPath` included, and the repository's folder.
    fn do_git(raiz: &Path) -> Option<(PathBuf, PathBuf)> {
        let o = subprocess::command("git").current_dir(raiz).args(["rev-parse", "--git-path", "hooks", "--git-common-dir"]).output().ok()?;
        let dito = String::from_utf8(o.stdout).ok().filter(|_| o.status.success())?;
        let mut linhas = dito.lines().map(|l| raiz.join(l));
        Some((linhas.next()?, linhas.next()?.canonicalize().ok()?))
    }

    /// bubblewrap's arguments. They are applied in order: a later mount covers an earlier one.
    #[derive(Default)]
    struct Args(Vec<OsString>);

    impl Args {
        fn opcao(&mut self, texto: &str) {
            self.0.extend(texto.split(' ').map(OsString::from));
        }

        fn vazia(&mut self, p: &Path) {
            self.0.extend(["--tmpfs".into(), p.into()]);
        }

        fn ligar(&mut self, como: &str, de: &Path, em: &Path) {
            self.0.extend([OsStr::new(como), de.as_ref(), em.as_ref()].map(OsString::from));
        }

        /// Mounts `p` where it already is.
        fn em_si(&mut self, como: &str, p: &Path) {
            self.ligar(como, p, p);
        }
    }

    pub fn montar(ajuste: &Ajuste, raiz: &Path, roda_codigo: bool) -> Result<Jaula, String> {
        let raiz = raiz.canonicalize().map_err(|e| format!("não achei a pasta do projeto: {e}"))?;
        let (escondidas, ferramentas) = da_pessoa(ajuste)?;
        if escondidas.iter().any(|e| e.starts_with(&raiz)) {
            return Err(format!("o projeto ({}) inclui a sua pasta pessoal, ou outra que ele esconde", raiz.display()));
        }
        let programa = subprocess::programa("bwrap").ok_or("o bubblewrap não está instalado (no Debian e no Ubuntu: sudo apt install bubblewrap)")?;
        let (ganchos, repositorio) = do_git(&raiz).unzip();
        let mut a = Args::default();
        a.opcao("--new-session --die-with-parent --unshare-user --unshare-pid --unshare-ipc --cap-drop ALL");
        if SEM_USERNS_NOVO.load(Ordering::Relaxed) {
            a.opcao("--disable-userns");
        }
        a.opcao("--ro-bind / / --dev /dev --proc /proc");
        let dispositivos = std::fs::read_dir("/dev").into_iter().flatten().flatten();
        for e in dispositivos.filter(|e| DISPOSITIVOS.iter().any(|d| e.file_name().to_string_lossy().starts_with(d))) {
            a.em_si("--dev-bind-try", &e.path());
        }
        for porta in PORTAS.iter().filter_map(|p| Path::new("/run").join(p).canonicalize().ok()).filter(|p| p.starts_with("/run/")) {
            if porta.is_dir() {
                a.vazia(&porta);
            } else {
                a.ligar("--ro-bind", Path::new("/dev/null"), &porta);
            }
        }
        a.em_si("--ro-bind-try", Path::new("/run/systemd/resolve"));
        if Path::new("/run/user").is_dir() {
            a.opcao(&format!("--perms 0700 --dir /run/user/{}", uid()));
        }
        if raiz.starts_with("/tmp") {
            a.vazia(Path::new("/tmp")); // a kept one could hold a link in the place of a folder above the project
        } else {
            a.ligar("--bind", &tmp_de(repositorio.as_ref().unwrap_or(&raiz))?, Path::new("/tmp"));
        }

        escondidas.iter().for_each(|p| a.vazia(p));
        ferramentas.iter().for_each(|p| a.em_si("--ro-bind-try", p));
        repositorio.iter().filter(|p| !p.starts_with(&raiz)).for_each(|p| a.em_si("--ro-bind", p)); // the one of a worktree
        let abertas: Vec<PathBuf> = [raiz.clone()].into_iter().chain(ajuste.grava.iter().filter_map(|p| p.canonicalize().ok())).collect();
        abertas.iter().for_each(|p| a.em_si("--bind", p));

        let (ha, faltam) = protegidos(&raiz, ganchos, roda_codigo);
        // An empty folder that is there may be one that another `anna` is still marking as its own.
        let fim = Fim::preparar(faltam.iter().chain(ha.iter().filter(|p| vazia(p)))).map_err(|e| format!("não consegui proteger o projeto: {e}"))?;
        // A mount protects a path only while the folders above it stay put: moving `tools` away and making another gets past the one on
        // `tools/hooks` (measured). A mount point cannot be moved, so each folder in between is mounted on itself.
        let acima: BTreeSet<&Path> = ha.iter().chain(&faltam).flat_map(|p| p.ancestors().skip(1).take_while(|x| *x != raiz)).collect();
        acima.into_iter().filter(|p| !ha.iter().any(|h| p.starts_with(h))).for_each(|p| a.em_si("--bind", p));
        ha.iter().for_each(|p| a.em_si("--ro-bind", p));
        for p in &faltam {
            a.vazia(p);
            a.0.extend(["--remount-ro".into(), p.into()]);
        }
        a.0.extend(["--chdir".into(), raiz.into()]);
        let visiveis = ferramentas.into_iter().chain(repositorio).chain(abertas).collect();
        Ok(Jaula { programa, args: a.0, roda_codigo, fim, escondidas, visiveis })
    }
}
