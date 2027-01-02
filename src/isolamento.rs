//! A command that runs without anybody approving it runs isolated from the person's files (0.18.0, ADR-007) and from the network
//! (0.19.0, ADR-008). Linux, through bubblewrap; elsewhere, and without it, everything runs as before.
//!
//! `make test`, `npm test` and `cargo test` run on their own, and they run whatever the project says. Measured on 29/12/2026 with
//! `anna` 0.17.0 and a made-up project: with no card, a test read a secret outside the project, wrote outside it, planted a git
//! hook and a task of the editor, and sent the secret over the network. Inside this it has only what the project needs:
//!
//! - **The person's files are out of sight.** The home folder is an empty one that lasts for the command, with the development
//!   tools of the real one, read-only (`FERRAMENTAS`). Other projects, other disks, keys and logins are not there.
//! - **Writes** stay in the project, in a `/tmp` of the repository's own and where the person's config says. In the project, not in
//!   `.git`, in the files that run code later (`guard::roda_depois`) nor in the ones that instruct an agent.
//! - **No network** but its own loopback (`rede`). A service of this machine, such as a database, is opened by the person, once for
//!   each project.
//! - **No way to the person's session.** `systemd-run --user`, a tmux server or Docker run a command outside for whoever can reach
//!   their sockets (measured). They live in `/run`, in `/tmp`, in the home folder and in the network, and none of those is there.
//!
//! What it is not: the project stays writable, so what is left there can run when somebody runs the project, with the network open.
//! What is outside the home folder stays readable. It is a limit on what a command reaches, not a boundary against code that breaks the
//! kernel.
//!
//! The shape follows anthropics/sandbox-runtime (`linux-sandbox-utils.ts`, Apache-2.0).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

#[cfg(target_os = "linux")]
pub use linux::Jaula;
#[cfg(target_os = "linux")]
use crate::rede;

/// The person's settings: `sandbox`, `sandbox_read`, `sandbox_write`, `sandbox_ports` and `sandbox_network` in the config,
/// `SHVIA_SANDBOX=off` in the environment. Never read from the project, which is what is being isolated.
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct Ajuste {
    pub desligado: bool,
    /// Folders of the home a command may also read (a library next to the project, a tool in an unusual place).
    pub le: Vec<PathBuf>,
    /// Folders outside the project a command may write to (a shared build folder, a compiler cache).
    pub grava: Vec<PathBuf>,
    /// Services of this machine that the commands of any project may use.
    pub portas: Portas,
    pub rede_aberta: bool,
}

/// Services of this machine, by the port, or by the file they listen on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Portas {
    Todas,
    So(BTreeSet<String>),
}

impl Default for Portas {
    fn default() -> Self {
        Portas::So(BTreeSet::new())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Estado {
    Ativo(Rede),
    Desligado,
    /// The reason, for the person.
    Indisponivel(String),
    /// macOS and Windows, for now.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    SemSuporte,
}

/// Of what runs isolated.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Rede {
    Fechada,
    /// By the person's config.
    Aberta,
    /// The files are isolated and the network could not be, for this reason.
    NaoFecha(String),
}

/// What a person can open to a command that failed in there.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Abrir {
    /// Services of this machine that it tried: for the project, from now on.
    Portas(BTreeSet<String>),
    /// The network, for this line, until `anna` exits. The files stay isolated.
    Rede,
    /// It runs outside: this line, until `anna` exits.
    Tudo,
    /// A single approved run may keep a service alive.
    Servico,
}

impl Abrir {
    /// What the yes is about, for the card.
    pub fn em_palavras(&self) -> String {
        match self {
            Abrir::Portas(nomes) if nomes.iter().all(|n| duravel(n)) => format!("abrir {}, para os comandos deste projeto", lista_de_portas(nomes)),
            Abrir::Portas(nomes) => format!("abrir {}, até o fim da sessão", lista_de_portas(nomes)),
            Abrir::Rede => "com a rede aberta, até o fim da sessão".into(),
            Abrir::Servico => "fora do isolamento só desta vez, mantendo o serviço em segundo plano".into(),
            Abrir::Tudo => "fora do isolamento, até o fim da sessão".into(),
        }
    }
}

/// `a porta 3307 (docker-proxy) desta máquina`, `as portas 3307 (docker-proxy), 6379 (redis) desta máquina`.
fn lista_de_portas(nomes: &BTreeSet<String>) -> String {
    #[cfg(target_os = "linux")]
    let quem = rede::quem(nomes);
    #[cfg(not(target_os = "linux"))]
    let quem = BTreeMap::<String, String>::new();
    let com_quem = |n: &String| quem.get(n).map_or(n.clone(), |q| format!("{n} ({q})"));
    let lista = nomes.iter().map(com_quem).collect::<Vec<_>>().join(", ");
    let tipo = match nomes.first() {
        Some(n) if nomes.len() == 1 && n.starts_with('/') => "o soquete",
        Some(_) if nomes.len() == 1 => "a porta",
        _ => "as portas",
    };
    format!("{tipo} {lista} desta máquina")
}

static INICIO: OnceLock<(Ajuste, PathBuf)> = OnceLock::new();
static ESTADO: OnceLock<Estado> = OnceLock::new();

/// What happened to each command line, until `anna` exits.
#[derive(Default)]
struct Sessao {
    /// The person let them run outside. A suite that needs Docker would otherwise ask at every run, and a question that always comes is one
    /// that nobody reads.
    fora: BTreeSet<String>,
    /// The person let them use the network.
    com_rede: BTreeSet<String>,
    /// Services of this machine that are not worth remembering (`duravel`).
    portas: BTreeSet<String>,
    /// Commands whose background service the engine stopped.
    stopped_services: BTreeSet<String>,
    /// They failed isolated, and this is what they missed.
    falhou: BTreeMap<String, Abrir>,
}

static SESSAO: LazyLock<Mutex<Sessao>> = LazyLock::new(Mutex::default);

fn sessao() -> MutexGuard<'static, Sessao> {
    SESSAO.lock().unwrap_or_else(|e| e.into_inner())
}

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
    matches!(estado(), Estado::Ativo(_))
}

/// Neither the config nor the system leaves the network open to what runs isolated.
pub fn rede_fechada() -> bool {
    *estado() == Estado::Ativo(Rede::Fechada)
}

/// What a command gets in there, for the model.
pub fn limites(rede_fechada: bool) -> String {
    let rede = if rede_fechada { ", não usa a rede" } else { "" };
    format!(
        "só grava no projeto e em um /tmp à parte, não altera o .git{rede} e não vê a pasta pessoal (só as ferramentas de desenvolvimento), \
         outros projetos, o Docker nem a sessão do desktop"
    )
}

/// Does this line, of the automatic list, run isolated?
pub fn isola(linha: &str) -> bool {
    ativo() && !sessao().fora.contains(linha)
}

/// What to ask the person for, when the model wants more for this line. `None` while it has not failed isolated: it may not need anything.
pub fn falta(linha: &str) -> Option<Abrir> {
    sessao().falhou.get(linha).cloned()
}

pub fn remember_service(line: &str) {
    sessao().stopped_services.insert(line.into());
}

pub fn stopped_service(line: &str) -> bool {
    sessao().stopped_services.contains(line)
}

/// The person said yes.
pub fn abrir(linha: &str, o_que: &Abrir) {
    let mut s = sessao();
    match o_que {
        Abrir::Servico => drop(s.stopped_services.remove(linha)),
        Abrir::Tudo => drop(s.fora.insert(linha.into())),
        Abrir::Rede => drop(s.com_rede.insert(linha.into())),
        Abrir::Portas(nomes) => {
            let (ficam, passam): (Vec<_>, Vec<_>) = nomes.iter().cloned().partition(|n| duravel(n));
            s.portas.extend(passam);
            #[cfg(target_os = "linux")]
            if let Err(ficam) = linux::guardar_portas(ficam) {
                s.portas.extend(ficam);
            }
            #[cfg(not(target_os = "linux"))]
            let _ = ficam;
        }
    }
}

/// A port of the range that the system gives to whoever asks for any is another program's tomorrow, so a yes for it does not last.
fn duravel(nome: &str) -> bool {
    #[cfg(target_os = "linux")]
    return !rede::passageira(nome);
    #[cfg(not(target_os = "linux"))]
    return !nome.is_empty();
}

/// The services of this machine that the commands of this project may use, for `anna config`.
pub fn portas_abertas() -> Portas {
    #[cfg(target_os = "linux")]
    if let Some((ajuste, raiz)) = INICIO.get() {
        return linux::portas_abertas(ajuste, raiz);
    }
    Portas::default()
}

/// Runs one command isolated: `rodar` starts what `Jaula::comando` gives and waits for it. Again, when it did not even start, because
/// something that bubblewrap was going to mount went away meanwhile: the socket of a server that restarts, a disk of Docker.
///
/// An error is not a reason to run without it. `roda_codigo`: the command runs code of the project, and does not only read.
pub fn isolado<T>(raiz: &Path, linha: &str, roda_codigo: bool, mut rodar: impl FnMut(&mut Jaula) -> T) -> Result<(T, Jaula), String> {
    let mut vezes = 0;
    loop {
        let mut j = jaula(raiz, linha, roda_codigo)?;
        let r = rodar(&mut j);
        vezes += 1;
        if vezes == 3 || j.comecou() {
            return Ok((r, j));
        }
    }
}

fn jaula(raiz: &Path, linha: &str, roda_codigo: bool) -> Result<Jaula, String> {
    #[cfg(target_os = "linux")]
    if let Some((ajuste, _)) = INICIO.get() {
        let com_rede = !rede_fechada() || sessao().com_rede.contains(linha);
        let uso = if roda_codigo { linux::Uso::Codigo } else { linux::Uso::Leitura };
        return linux::montar(ajuste, raiz, uso, com_rede).inspect_err(|_| drop(sessao().falhou.insert(linha.into(), Abrir::Tudo)));
    }
    let _ = (raiz, linha, roda_codigo);
    Err("não há isolamento aqui".into())
}

/// Where there is no isolation, there is never one of these.
#[cfg(not(target_os = "linux"))]
pub enum Jaula {}

#[cfg(not(target_os = "linux"))]
impl Jaula {
    pub fn comando(&mut self, _linha: &str) -> std::process::Command {
        match *self {}
    }

    pub fn encerrar(&mut self) {
        match *self {}
    }

    fn comecou(&self) -> bool {
        match *self {}
    }

    pub fn terminou(&self, _linha: &str, _passou: bool, _saida: &str) -> Option<String> {
        match *self {}
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{limites, lista_de_portas, sessao, Abrir, Ajuste, Estado, Portas, Rede};
    use crate::fim::{nossa, vazia, Fim};
    use crate::{guard, rede, subprocess, tools::eh_arquivo_de_instrucao};
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::{OsStr, OsString};
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::{Component, Path, PathBuf};
    use std::process::{Command, Stdio};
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

    /// What a program of the system needs from `/run`: NixOS keeps its programs and its graphics driver there. The rest of `/run` is where
    /// programs listen, and whoever reaches Docker, `systemd --user`, D-Bus or tmux there runs commands outside, or asks the network
    /// for something. The resolver's configuration comes in by itself (`da_pessoa`).
    const DE_RUN: &[&str] =
        &["/run/current-system", "/run/booted-system", "/run/wrappers", "/run/opengl-driver", "/run/opengl-driver-32"];

    /// Out of sight with the home folder: where programs listen, other disks, and what programs leave in `/var/tmp`.
    const OUTRAS: &[&str] = &["/run", "/var/run", "/mnt", "/media", "/var/tmp", "/var/snap", "/var/lib/lxd", "/var/lib/incus"];

    /// In a `/dev` of its own the graphics card and the virtual machines are missing, and a test that uses them would change its
    /// result without a word.
    const DISPOSITIVOS: &[&str] = &["dri", "kfd", "kvm", "nvidia"];

    /// Folders that run code later. While a command that could make them runs, an empty one holds the place of each that is missing.
    const PASTAS_QUE_RODAM_DEPOIS: &[&str] = &[".git", ".vscode", ".idea", ".claude", ".cursor", ".codex", ".gemini"];

    /// Services of this machine that one command may ask the person for at once. A project uses a database, a cache, a mail server.
    const MUITAS: usize = 5;

    /// `--disable-userns` came in bubblewrap 0.8. Without it a program can make a namespace of its own and undo mounts there.
    static SEM_USERNS_NOVO: AtomicBool = AtomicBool::new(true);

    /// What the isolation is for: to see whether it works here, a command that only reads, or one that runs code of the project.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Uso {
        Ensaio,
        Leitura,
        Codigo,
    }

    pub fn experimentar(ajuste: &Ajuste, raiz: &Path) -> Estado {
        let mut motivo = String::new();
        let mut probe_failed = false;
        let mut testar = |com_rede: bool| {
            // Twice, or one stumble leaves the whole session without that option: bubblewrap fails when a disk of the machine goes away while
            // it starts, and Docker takes one away with each container (1 in 5,000 starts, measured).
            for sem_novo in [true, true, false] {
                SEM_USERNS_NOVO.store(sem_novo, Ordering::Relaxed);
                let (erro, ran_bwrap) = match montar(ajuste, raiz, Uso::Ensaio, com_rede).map(|mut j| j.comando("true").current_dir("/").output()) {
                    Ok(Ok(o)) if o.status.success() => return true,
                    Ok(Ok(o)) => (String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("bwrap falhou").into(), true),
                    Ok(Err(e)) => (format!("não consegui rodar o bubblewrap: {e}"), false),
                    Err(e) => (e, false),
                };
                if motivo.is_empty() {
                    motivo = erro;
                    probe_failed = ran_bwrap;
                }
            }
            false
        };
        if !ajuste.rede_aberta && testar(false) {
            return Estado::Ativo(Rede::Fechada);
        }
        // Some systems allow the rest, and refuse a network of its own.
        if testar(true) {
            return Estado::Ativo(if ajuste.rede_aberta { Rede::Aberta } else { Rede::NaoFecha(motivo) });
        }
        // Only a failed bubblewrap run can have this cause. Preserve setup errors
        // such as a missing executable, and never change the host policy here.
        if probe_failed && std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
            .is_ok_and(|value| value.trim() == "1")
        {
            motivo = format!(
                "O AppArmor restringe namespaces de usuário e pode ter bloqueado o bubblewrap. \
                 No Ubuntu 24.04, peça ao administrador para permitir userns só para /usr/bin/bwrap \
                 e rode anna config novamente. Veja https://github.com/samirhvbr/shvia-code/blob/master/docs/USER-GUIDE.md#ubuntu-2404 — {motivo}"
            );
        }
        Estado::Indisponivel(motivo)
    }

    /// One command's isolation, dropped after the command.
    pub struct Jaula {
        programa: PathBuf,
        args: Vec<OsString>,
        roda_codigo: bool,
        fim: Fim,
        /// Out of sight, except for `visiveis`.
        escondidas: Vec<PathBuf>,
        visiveis: Vec<PathBuf>,
        com_rede: bool,
        /// What joins it to the services of this machine, and what goes inside as standard input for that.
        ponte: Option<rede::Ponte>,
        canal: Option<OwnedFd>,
    }

    impl Jaula {
        /// `sh -c <linha>`, inside. Its standard input is taken: do not set another.
        pub fn comando(&mut self, linha: &str) -> Command {
            // A command that only reads runs the system's `ls`, and not one that the project has: this one is not held back from as much.
            let novo = if self.roda_codigo { subprocess::da_pessoa } else { subprocess::command };
            let mut c = novo(&self.programa);
            // The temporary folder is the one mounted on /tmp.
            for v in ["TMPDIR", "TMP", "TEMP"] {
                c.env_remove(v);
            }
            // The home folder does not last, and this `/tmp` does. Without a cache that does, Go rebuilds everything, npm downloads again,
            // and it asks the network for its own latest version at every run.
            c.env("GOCACHE", "/tmp/go-build").env("npm_config_cache", "/tmp/npm").env("npm_config_update_notifier", "false");
            c.stdin(self.canal.take().map_or_else(Stdio::null, Stdio::from));
            self.fim.acompanhar(&mut c);
            c.args(&self.args).args(["sh", "-c", linha]);
            c
        }

        /// Ends what the command left running in there, which may still hold its output open.
        pub fn encerrar(&mut self) {
            self.fim.esvaziar();
        }

        /// After the command: did it start? Without a network of its own nobody inside says so, and the answer is yes.
        pub(super) fn comecou(&self) -> bool {
            self.ponte.as_ref().is_none_or(rede::Ponte::comecou)
        }

        /// After the command: when the isolation may be what made it fail, what to tell the model. What it missed is remembered, and is what
        /// the person is asked for if the model wants it (`falta`).
        pub fn terminou(&self, linha: &str, passou: bool, saida: &str) -> Option<String> {
            if passou {
                sessao().falhou.remove(linha);
                return None;
            }
            let (portas, saiu) = self.ponte.as_ref().map(rede::Ponte::tentou).unwrap_or_default();
            if portas.len() > MUITAS {
                // A yes would open all of them, and the one that matters would be in the middle of the list.
                sessao().falhou.remove(linha);
                return Some(format!(
                    "[isolado] Este comando tentou usar {} serviços desta máquina, o que parece uma varredura, e nenhum se abre por um cartão. Se o \
                     projeto usa mesmo algum, diga à pessoa qual: ela o escreve em sandbox_ports, no config.toml.",
                    portas.len()
                ));
            }
            let mut tentou = String::new();
            if !portas.is_empty() {
                tentou += &format!(" Ele tentou usar {}, e isso fica fora do alcance.", lista_de_portas(&portas));
            }
            if saiu {
                // A download that a build does by itself also needs to write in a tool's folder. The command that only downloads asks, and
                // what comes after it stays isolated.
                tentou += " Ele tentou sair para a rede; se era para baixar dependências, rode o comando que só baixa (cargo fetch, npm install).";
            }
            let faltou = if !portas.is_empty() { Abrir::Portas(portas) } else if saiu { Abrir::Rede } else { Abrir::Tudo };
            let avisa = faltou != Abrir::Tudo || self.pode_ter_barrado(saida);
            sessao().falhou.insert(linha.into(), faltou);
            avisa.then(|| format!(
                "[isolado] Este comando roda sem ninguém aprovar, por isso {}.{tentou} Se foi o isolamento que o fez falhar, ou demorar (na \
                 primeira vez esse /tmp está vazio, sem os caches), repita o MESMO comando com outside_sandbox=true e diga em why o motivo: \
                 a pessoa decide.",
                limites(!self.com_rede)
            ))
        }

        /// Only a guess, from what it printed.
        fn pode_ter_barrado(&self, saida: &str) -> bool {
            const SINAIS: &[&str] = &[
                // A write in `.git`, in a protected name or outside the project; the last two are that name replaced by a rename.
                "Read-only file system", "Sistema de arquivos somente para leitura", "EROFS",
                "Device or resource busy", "Dispositivo ou recurso está ocupado",
                "docker.sock", "Cannot connect to the Docker daemon",
                "Failed to connect to bus", "Failed to connect to user scope bus",
                // No keys and no logins. In here ssh also sees its own system files as somebody else's.
                "Could not read from remote repository", "Host key verification failed", "Permission denied (publickey",
                "Bad owner or permissions on /etc/ssh", "gh auth login", "ENEEDAUTH", "Could not resolve host",
                // Chromium wants a sandbox of its own, which does not open inside another.
                "No usable sandbox", "sandboxing failed",
                "bwrap: ", "\nERRO: timeout de ",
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

    fn pasta_da_anna() -> Result<PathBuf, String> {
        let base = std::env::temp_dir().join(format!("anna-{}", uid()));
        pasta_privada(&base)?;
        Ok(base)
    }

    /// The `/tmp` of a repository, kept between commands and shared by its worktrees: a suite that caches there took 7 times longer
    /// with an empty one, and the time limit can stop it before the cache is ready.
    fn tmp_de(repositorio: &Path) -> Result<PathBuf, String> {
        let mut h = DefaultHasher::new();
        repositorio.hash(&mut h);
        let p = pasta_da_anna()?.join(format!("{:016x}", h.finish()));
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
        let mut escondidas: Vec<PathBuf> = OUTRAS.iter().filter_map(|p| Path::new(p).canonicalize().ok()).chain([casa.clone()]).collect();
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
        let do_sistema = DE_RUN.iter().map(PathBuf::from).chain(Path::new("/etc/resolv.conf").canonicalize());
        let visiveis = FERRAMENTAS.iter().map(lugar).filter(|p| !tem_senha(p)).chain(VARIAVEIS.iter().filter_map(|v| var(v))).chain(no_path);
        let visiveis = visiveis.chain(do_sistema).chain(ajuste.le.clone());
        let visiveis = visiveis.map(|p| real(&p)).filter(|p| p.exists() && escondidas.iter().any(|e| p.starts_with(e) && p != e)).collect();
        Ok((escondidas, visiveis))
    }

    /// What in the project the command may not change: (what is there, the folders that are missing).
    ///
    /// The whole `.git`, and not only its hooks and config: a `.git/commondir`, or a repository of the command's own put in the index,
    /// makes the person's next `git status` run its code just the same (measured). Nothing that runs with no card writes there.
    fn protegidos(raiz: &Path, ganchos: Option<PathBuf>, roda_codigo: bool) -> Result<(BTreeSet<PathBuf>, BTreeSet<PathBuf>), String> {
        let no_topo = std::fs::read_dir(raiz).into_iter().flatten().flatten().filter(|e| {
            let nome = e.file_name().to_string_lossy().into_owned();
            eh_arquivo_de_instrucao(&e.path()) || guard::nome_roda_depois(&if e.path().is_dir() { format!("{nome}/x") } else { nome })
        });
        let mut nomes: Vec<PathBuf> = no_topo.map(|e| e.path()).chain(PASTAS_QUE_RODAM_DEPOIS.iter().map(|n| raiz.join(n))).collect();
        if roda_codigo {
            nomes.extend(ganchos);
            nomes.extend(submodulos(raiz)?);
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
        Ok((ha, faltam))
    }

    fn git_metadata(raiz: &Path, args: &[&str]) -> Result<Option<String>, String> {
        let mut git = subprocess::command("git");
        match crate::tools::command_output(git.current_dir(raiz).args(args), None) {
            Ok(o) if o.status.success() => Ok(Some(String::from_utf8_lossy(&o.stdout).into_owned())),
            // An interrupted lookup must not silently omit the protected paths.
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => Err(e.to_string()),
            _ => Ok(None),
        }
    }

    /// The `.git` of each repository inside this one: `git status` goes into them, and runs what their config says (measured). One
    /// that was not fetched has no `.git`, and an empty one there breaks `git status`: its folder is what stays as it is.
    fn submodulos(raiz: &Path) -> Result<Vec<PathBuf>, String> {
        let lista = git_metadata(raiz, &["ls-files", "--stage", "-z"])?.unwrap_or_default();
        let pastas = lista.split('\0').filter(|l| l.starts_with("160000 ")).filter_map(|l| Some(raiz.join(l.split_once('\t')?.1)));
        Ok(pastas.map(|p| Some(p.join(".git")).filter(|g| g.exists()).unwrap_or(p)).collect())
    }

    /// Where Git looks for hooks, including core.hooksPath, and the shared repository directory.
    fn do_git(raiz: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
        let paths = git_metadata(raiz, &["rev-parse", "--git-path", "hooks", "--git-common-dir"])?;
        Ok(paths.and_then(|dito| {
            let mut linhas = dito.lines().map(|l| raiz.join(l));
            Some((linhas.next()?, linhas.next()?.canonicalize().ok()?))
        }))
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

    pub fn montar(ajuste: &Ajuste, raiz: &Path, uso: Uso, com_rede: bool) -> Result<Jaula, String> {
        let raiz = raiz.canonicalize().map_err(|e| format!("não achei a pasta do projeto: {e}"))?;
        let (escondidas, ferramentas) = da_pessoa(ajuste)?;
        if escondidas.iter().any(|e| e.starts_with(&raiz)) {
            return Err(format!("o projeto ({}) inclui a sua pasta pessoal, ou outra que ele esconde", raiz.display()));
        }
        let programa = subprocess::programa("bwrap").ok_or("o bubblewrap não está instalado (no Debian e no Ubuntu: sudo apt install bubblewrap)")?;
        let (ganchos, repositorio) = do_git(&raiz)?.unzip();
        let mut a = Args::default();
        a.opcao("--new-session --die-with-parent --unshare-user --unshare-pid --unshare-ipc --cap-drop ALL");
        if SEM_USERNS_NOVO.load(Ordering::Relaxed) {
            a.opcao("--disable-userns");
        }
        if !com_rede {
            a.opcao("--unshare-net");
        }
        a.opcao("--ro-bind / / --dev /dev --proc /proc");
        let dispositivos = std::fs::read_dir("/dev").into_iter().flatten().flatten();
        for e in dispositivos.filter(|e| DISPOSITIVOS.iter().any(|d| e.file_name().to_string_lossy().starts_with(d))) {
            a.em_si("--dev-bind-try", &e.path());
        }
        if raiz.starts_with("/tmp") {
            a.vazia(Path::new("/tmp")); // a kept one could hold a link in the place of a folder above the project
        } else {
            a.ligar("--bind", &tmp_de(repositorio.as_ref().unwrap_or(&raiz))?, Path::new("/tmp"));
        }

        escondidas.iter().for_each(|p| a.vazia(p));
        a.opcao(&format!("--perms 0700 --dir /run/user/{}", uid()));
        ferramentas.iter().for_each(|p| a.em_si("--ro-bind-try", p));
        repositorio.iter().filter(|p| !p.starts_with(&raiz)).for_each(|p| a.em_si("--ro-bind", p)); // the one of a worktree
        let abertas: Vec<PathBuf> = [raiz.clone()].into_iter().chain(ajuste.grava.iter().filter_map(|p| p.canonicalize().ok())).collect();
        abertas.iter().for_each(|p| a.em_si("--bind", p));

        let (ha, faltam) = protegidos(&raiz, ganchos, uso == Uso::Codigo)?;
        // An empty folder that is there may be one that another `anna` is still marking as its own.
        let fim = Fim::preparar(faltam.iter().chain(ha.iter().filter(|p| vazia(p)))).map_err(|e| format!("não consegui proteger o projeto: {e}"))?;
        let (mut ponte, mut canal, mut porteiro) = (None, None, Vec::new());
        if !com_rede && uso != Uso::Leitura {
            let anna = rede::programa().ok_or("não achei o programa da própria anna")?;
            a.ligar("--ro-bind", &anna, Path::new(rede::DENTRO));
            let liberadas = abertas_em(ajuste, repositorio.as_ref().unwrap_or(&raiz));
            let a_vista = |p: &Path| {
                let mostrada = ferramentas.iter().chain(&repositorio).chain(&abertas).any(|v| p.starts_with(v));
                mostrada || !escondidas.iter().map(PathBuf::as_path).chain(["/tmp", "/dev"].map(Path::new)).any(|e| p.starts_with(e))
            };
            let (p, entrada, servicos) = rede::Ponte::nova(&liberadas, &raiz, a_vista, &pasta_da_anna()?).map_err(|e| format!("não consegui isolar a rede: {e}"))?;
            porteiro.extend([rede::DENTRO.into(), rede::PORTEIRO.into()]);
            porteiro.extend(servicos.into_iter().chain(["--".into()]));
            (ponte, canal) = (Some(p), Some(entrada));
        }
        let falsos = ponte.as_ref().map_or(&[][..], |p| &p.falsos);
        // A mount protects a path only while the folders above it stay put: moving `tools` away and making another gets past the one on
        // `tools/hooks`, and a socket whose folder was moved is not where its name says when the next command starts (both measured). A
        // mount point cannot be moved, so each folder between it and the one that the command may write in is mounted on itself.
        let entre = |p: &'_ PathBuf| -> Vec<PathBuf> {
            let gravavel = p.ancestors().skip(1).position(|x| abertas.iter().any(|a| a == x));
            p.ancestors().skip(1).take(gravavel.unwrap_or(0)).map(PathBuf::from).collect()
        };
        let acima: BTreeSet<PathBuf> = ha.iter().chain(&faltam).chain(falsos.iter().map(|(_, real)| real)).flat_map(entre).collect();
        acima.iter().filter(|p| !ha.iter().any(|h| p.starts_with(h))).for_each(|p| a.em_si("--bind", p));
        ha.iter().for_each(|p| a.em_si("--ro-bind", p));
        for p in &faltam {
            a.vazia(p);
            a.0.extend(["--remount-ro".into(), p.into()]);
        }
        falsos.iter().for_each(|(falso, real)| a.ligar("--ro-bind", falso, real));
        a.0.extend(["--chdir".into(), raiz.into()]);
        a.0.extend(porteiro);
        let visiveis = ferramentas.into_iter().chain(repositorio).chain(abertas).collect();
        Ok(Jaula { programa, args: a.0, roda_codigo: uso == Uso::Codigo, fim, escondidas, visiveis, com_rede, ponte, canal })
    }

    /// `~/.shvia-code/ports.toml`, next to the sessions: for each repository, the services of this machine that its commands may use.
    /// The person takes one back by erasing it from there.
    fn arquivo_de_portas() -> Option<PathBuf> {
        Some(directories::BaseDirs::new()?.home_dir().join(".shvia-code/ports.toml"))
    }

    fn portas_guardadas() -> BTreeMap<String, BTreeSet<String>> {
        let texto = arquivo_de_portas().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        toml::from_str(&texto).unwrap_or_default()
    }

    fn abertas_em(ajuste: &Ajuste, repositorio: &Path) -> Portas {
        let Portas::So(do_config) = &ajuste.portas else { return Portas::Todas };
        let guardadas = portas_guardadas().remove(&*repositorio.to_string_lossy()).unwrap_or_default();
        Portas::So(do_config.iter().cloned().chain(guardadas).chain(sessao().portas.iter().cloned()).collect())
    }

    /// Its worktrees share what the person opened, as they share the `/tmp`.
    fn repositorio_de(raiz: &Path) -> PathBuf {
        let raiz = raiz.canonicalize().unwrap_or_else(|_| raiz.into());
        do_git(&raiz).ok().flatten().map_or(raiz, |(_, r)| r)
    }

    pub fn portas_abertas(ajuste: &Ajuste, raiz: &Path) -> Portas {
        abertas_em(ajuste, &repositorio_de(raiz))
    }

    /// Gives them back when they could not be kept.
    pub fn guardar_portas(nomes: Vec<String>) -> Result<(), Vec<String>> {
        let guardar = || -> Option<()> {
            let (arquivo, (_, raiz)) = (arquivo_de_portas()?, super::INICIO.get()?);
            let mut todas = portas_guardadas();
            todas.entry(repositorio_de(raiz).to_string_lossy().into()).or_default().extend(nomes.iter().cloned());
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(arquivo.parent()?).ok()?;
            // Whole or not at all: another `anna` may be reading it.
            let novo = arquivo.with_extension(format!("toml.{}", std::process::id()));
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&novo).ok()?;
            std::io::Write::write_all(&mut f, toml::to_string(&todas).ok()?.as_bytes()).ok()?;
            std::fs::rename(&novo, &arquivo).ok()
        };
        if nomes.is_empty() { Ok(()) } else { guardar().ok_or(nomes.clone()) }
    }
}
