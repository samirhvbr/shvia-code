//! The network of an isolated command (0.19.0, ADR-008): its own loopback, and the services of this machine that the person opened.
//!
//! A test starts servers and reaches them, as before. What it does not reach is everything else: the internet, the local network, the
//! other programs of this machine on `127.0.0.1` (a database, but also a browser or a desktop that takes orders there) and the
//! abstract sockets, where an X11 desktop listens.
//!
//! **How a service of this machine gets in.** The first program to run inside is `anna` itself (`porteiro`). It listens, in there,
//! where each service listens out here, hands the listening sockets to the `anna` outside and becomes the command. So whoever connects
//! is answered from outside, which joins the two ends if the person opened that service, and otherwise hangs up and remembers that it
//! was tried. Nothing of `anna` stays inside for the command to talk to.
//!
//! **A service that listens on a file** is reached from any network, by whoever sees the file. The databases of `/run`, which is out of sight,
//! come in like the ports. Over any other file that stays in sight (`/var/lib/mysql/mysql.sock`, one inside the project) goes one of
//! `anna`'s, which hangs up and remembers, until the person opens it.
//!
//! **How it is known that the command wanted out.** The kernel counts, for each network, what it could not send for lack of a route.
//! The doorkeeper hands those counters over too, and they are read after the command ends.

use crate::isolamento::Portas;
use rustix::net::{
    bind, listen, recvmsg, sendmsg, socket_with, socketpair, sockopt, AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags,
    SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketFlags, SocketType,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, IoSlice, IoSliceMut, Read, Seek};
use std::mem::MaybeUninit;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{copy_bidirectional, AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};

/// First argument of an `anna` that is the doorkeeper of an isolated command. Internal: it is not in `--help`.
pub const PORTEIRO: &str = "__porteiro";

/// Where databases listen on a file, in `/run`. Nothing else of it is a service that a test uses.
const SOQUETES: &[&str] = &["/run/mysqld", "/run/postgresql", "/run/redis", "/run/memcached", "/run/mongodb"];

/// Inside, only root listens below this. A local web server on port 80 stays closed, and is not in what was tried.
const PRIMEIRA_PORTA: u16 = 1024;

/// Each one is an open file of `anna` while the command runs, and the usual limit is 1024. The ones beyond it stay closed.
const MAXIMO: usize = 500;

const CONTADORES: [&str; 2] = ["/proc/self/net/snmp", "/proc/self/net/snmp6"];

/// Where a service of this machine listens.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Onde {
    Tcp(SocketAddr),
    Arquivo(PathBuf),
}

impl FromStr for Onde {
    type Err = std::net::AddrParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.starts_with('/') { Ok(Onde::Arquivo(s.into())) } else { s.parse().map(Onde::Tcp) }
    }
}

impl std::fmt::Display for Onde {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Onde::Tcp(a) => a.fmt(f),
            Onde::Arquivo(p) => p.display().fmt(f),
        }
    }
}

trait Ponta: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Ponta for T {}

enum Ouvinte {
    Tcp(TcpListener),
    Arquivo(UnixListener),
}

impl Ouvinte {
    async fn aceitar(&self) -> io::Result<Box<dyn Ponta>> {
        Ok(match self {
            Ouvinte::Tcp(l) => {
                let c = l.accept().await?.0;
                c.set_nodelay(true)?;
                Box::new(c)
            }
            Ouvinte::Arquivo(l) => Box::new(l.accept().await?.0),
        })
    }
}

impl Onde {
    /// How the person names it, in the config and in the answer: the port, or the file.
    fn nome(&self) -> String {
        match self {
            Onde::Tcp(a) => a.port().to_string(),
            Onde::Arquivo(p) => p.display().to_string(),
        }
    }

    /// Listens, inside, at the same place.
    fn ouvir(&self) -> io::Result<OwnedFd> {
        let a = match self {
            Onde::Arquivo(p) => {
                std::fs::create_dir_all(p.parent().unwrap_or(p))?;
                return Ok(std::os::unix::net::UnixListener::bind(p)?.into());
            }
            Onde::Tcp(a) => a,
        };
        let s = socket_with(if a.is_ipv6() { AddressFamily::INET6 } else { AddressFamily::INET }, SocketType::STREAM, SocketFlags::CLOEXEC, None)?;
        if a.is_ipv6() {
            sockopt::set_ipv6_v6only(&s, true)?; // `0.0.0.0` with the same port is another one of the list
        }
        bind(&s, a)?;
        listen(&s, 128)?;
        Ok(s)
    }

    /// The listening socket that came from inside.
    fn ouvinte(&self, s: OwnedFd) -> io::Result<Ouvinte> {
        Ok(match self {
            Onde::Tcp(_) => {
                let s = std::net::TcpListener::from(s);
                s.set_nonblocking(true)?;
                Ouvinte::Tcp(TcpListener::from_std(s)?)
            }
            Onde::Arquivo(_) => {
                let s = std::os::unix::net::UnixListener::from(s);
                s.set_nonblocking(true)?;
                Ouvinte::Arquivo(UnixListener::from_std(s)?)
            }
        })
    }

    /// The real service, out here.
    async fn ligar(&self) -> io::Result<Box<dyn Ponta>> {
        Ok(match self {
            Onde::Tcp(a) => {
                let ip = match a.ip() {
                    IpAddr::V4(i) if i.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
                    IpAddr::V6(i) if i.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
                    ip => ip,
                };
                let c = TcpStream::connect((ip, a.port())).await?;
                c.set_nodelay(true)?; // or each question to a database waits for the answer to the packet before it
                Box::new(c)
            }
            Onde::Arquivo(p) => Box::new(UnixStream::connect(p).await?),
        })
    }
}

/// A listening TCP socket: its address, the account of who listens, and its number.
type Escuta = (SocketAddr, String, String);

/// The ones of a `/proc/net/tcp`, on any address.
fn ouvindo(tabela: &str) -> Vec<Escuta> {
    let linha = |l: &str| {
        let campos: Vec<&str> = l.split_whitespace().take(10).collect();
        let [_, local, _, "0A", _, _, _, conta, _, soquete] = campos[..] else { return None };
        let (ip, porta) = local.split_once(':')?;
        // Each 32-bit word is printed as a number of this machine.
        let palavra = |i: usize| u32::from_str_radix(ip.get(i * 8..i * 8 + 8)?, 16).ok().map(u32::to_ne_bytes);
        let bytes: Vec<u8> = (0..ip.len() / 8).filter_map(palavra).flatten().collect();
        let ip = match bytes.len() {
            4 => IpAddr::from(<[u8; 4]>::try_from(bytes).ok()?),
            16 => IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?).to_canonical(),
            _ => return None,
        };
        Some((SocketAddr::new(ip, u16::from_str_radix(porta, 16).ok()?), conta.into(), soquete.into()))
    };
    tabela.lines().skip(1).filter_map(linha).collect()
}

fn escutas() -> Vec<Escuta> {
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|t| std::fs::read_to_string(t).ok()).flat_map(|t| ouvindo(&t)).collect()
}

/// Who listens on each of those ports, as far as this account can see: the program or, when it is of another account, the name of the
/// account. The reason on the card is written by the model, and this is not.
pub fn quem(portas: &BTreeSet<String>) -> BTreeMap<String, String> {
    let ler = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
    let mut escutas: Vec<_> = escutas().into_iter().map(|(a, conta, soquete)| (a.port().to_string(), conta, format!("socket:[{soquete}]"))).collect();
    escutas.retain(|(porta, ..)| portas.contains(porta));
    let contas = ler(Path::new("/etc/passwd"));
    let mut nomes = BTreeMap::new();
    for (porta, conta, _) in &escutas {
        let dela = contas.lines().find(|l| l.split(':').nth(2) == Some(conta));
        nomes.extend(dela.and_then(|l| l.split(':').next()).map(|n| (porta.clone(), n.to_string())));
    }
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten().map(|p| p.path()) {
        let abertos = std::fs::read_dir(p.join("fd")).into_iter().flatten().flatten();
        let abertos: BTreeSet<PathBuf> = abertos.filter_map(|f| std::fs::read_link(f.path()).ok()).collect();
        // A port of a container is held by a program of root, which says it in its command line.
        let linha = ler(&p.join("cmdline"));
        let publicada = linha.split('\0').skip_while(|a| *a != "-host-port").nth(1);
        for (porta, _, soquete) in &escutas {
            if publicada == Some(porta) || abertos.contains(Path::new(soquete)) {
                nomes.insert(porta.clone(), ler(&p.join("comm")).trim().to_string());
            }
        }
    }
    nomes
}

/// What a program reaches without leaving this machine.
fn servicos() -> BTreeSet<Onde> {
    let mut enderecos: Vec<SocketAddr> = escutas().into_iter().map(|(a, ..)| a).collect();
    enderecos.retain(|a| (a.ip().is_loopback() || a.ip().is_unspecified()) && a.port() >= PRIMEIRA_PORTA);
    // One that listens on `::` usually answers IPv4 too, and only the IPv6 table has it.
    let v4: BTreeSet<u16> = enderecos.iter().filter(|a| a.is_ipv4()).map(|a| a.port()).collect();
    let so_v6 = enderecos.iter().filter(|a| a.is_ipv6() && a.ip().is_unspecified() && !v4.contains(&a.port()));
    let tambem: Vec<SocketAddr> = so_v6.map(|a| (Ipv4Addr::UNSPECIFIED, a.port()).into()).collect();
    let arquivos = SOQUETES.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten();
    let arquivos = arquivos.filter(|e| e.file_type().is_ok_and(|t| t.is_socket())).map(|e| Onde::Arquivo(e.path()));
    arquivos.chain(enderecos.into_iter().chain(tambem).map(Onde::Tcp)).take(MAXIMO).collect()
}

/// What comes after the seven columns of a line of `/proc/net/unix`: the name of the socket, as its program gave it. It can have spaces and
/// any byte, so this is not read as text. `@` is for one that is no file.
fn nome_do_soquete(linha: &[u8]) -> Option<PathBuf> {
    let mut resto = linha;
    for _ in 0..7 {
        let coluna = resto.trim_ascii_start();
        resto = &coluna[coluna.iter().position(|b| *b == b' ')?..];
    }
    resto.get(1..).filter(|nome| !matches!(nome, [] | [b'@', ..])).map(|nome| OsStr::from_bytes(nome).into())
}

/// The files that some program of this machine listens on. One that a container opened, or that is new since the command started, is not here.
fn soquetes_em_arquivo(raiz: &Path) -> BTreeSet<PathBuf> {
    let tabela = std::fs::read("/proc/net/unix").unwrap_or_default();
    let (mut arquivos, relativos): (Vec<PathBuf>, Vec<PathBuf>) = tabela.split(|b| *b == b'\n').skip(1).filter_map(nome_do_soquete).partition(|n| n.is_absolute());
    if !relativos.is_empty() {
        // `./.overmind.sock` starts from the folder that its program was in. Which one is not said, so each folder that a program is in now
        // is tried, and the project.
        let programas = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        let pastas: BTreeSet<PathBuf> = programas.filter_map(|p| std::fs::read_link(p.path().join("cwd")).ok()).chain([raiz.into()]).collect();
        arquivos.extend(pastas.iter().flat_map(|p| relativos.iter().map(|r| p.join(r))));
    }
    let arquivos = arquivos.into_iter().filter_map(|p| p.canonicalize().ok());
    arquivos.filter(|p| p.metadata().is_ok_and(|m| m.file_type().is_socket())).collect()
}

/// `qual` and the open file that goes with it, to the other side.
fn mandar(canal: BorrowedFd, qual: u16, arquivo: Option<BorrowedFd>) -> io::Result<()> {
    let mut espaco = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut anexo = SendAncillaryBuffer::new(&mut espaco);
    let arquivos: Vec<BorrowedFd> = arquivo.into_iter().collect();
    if !arquivos.is_empty() {
        anexo.push(SendAncillaryMessage::ScmRights(&arquivos));
    }
    sendmsg(canal, &[IoSlice::new(&qual.to_ne_bytes())], &mut anexo, SendFlags::NOSIGNAL)?;
    Ok(())
}

/// The next one, or `None` when they end, or when who sends them did not come to be.
fn receber(canal: &OwnedFd) -> Option<(usize, OwnedFd)> {
    let mut espaco = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut anexo = RecvAncillaryBuffer::new(&mut espaco);
    let mut qual = [0u8; 2];
    recvmsg(canal, &mut [IoSliceMut::new(&mut qual)], &mut anexo, RecvFlags::CMSG_CLOEXEC).ok()?;
    let arquivo = anexo.drain().find_map(|m| match m {
        RecvAncillaryMessage::ScmRights(mut a) => a.next(),
        _ => None,
    });
    Some((u16::from_ne_bytes(qual).into(), arquivo?))
}

/// When this process is the doorkeeper, does its work and becomes the command. Otherwise it returns.
///
/// `anna __porteiro <service>… -- <command>…`, with the way to the `anna` outside as standard input.
pub fn porteiro() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_none_or(|a| a != PORTEIRO) {
        return;
    }
    let fim = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let entrada = io::stdin();
    let canal = entrada.as_fd();
    let onde = args[1..fim].iter().map(|a| a.to_str().and_then(|a| a.parse::<Onde>().ok()));
    for (i, onde) in onde.enumerate() {
        // Not all of them can be made: without IPv6, for one. That one stays closed.
        if let Some(s) = onde.and_then(|o| o.ouvir().ok()) {
            let _ = mandar(canal, i as u16, Some(s.as_fd()));
        }
    }
    for c in CONTADORES.iter().filter_map(|c| File::open(c).ok()) {
        let _ = mandar(canal, u16::MAX, Some(c.as_fd()));
    }
    let _ = mandar(canal, u16::MAX, None);
    // The way out ends here: what comes next must not have it, and reads nothing.
    let sem_canal = File::open("/dev/null").is_ok_and(|n| rustix::stdio::dup2_stdin(n).is_ok());
    if let (true, Some((programa, resto))) = (sem_canal, args.get(fim + 1..).and_then(|c| c.split_first())) {
        let erro = std::process::Command::new(programa).args(resto).exec();
        eprintln!("bwrap: {}: {erro}", programa.display());
    }
    std::process::exit(127);
}

#[derive(Default)]
struct Visto {
    comecou: AtomicBool,
    tentadas: Mutex<BTreeSet<String>>,
    contadores: Mutex<Vec<File>>,
}

/// The side of `anna`, out here, while one command runs.
pub struct Ponte {
    servindo: Option<tokio::runtime::Runtime>,
    visto: Arc<Visto>,
    /// Nothing comes through it. It closes when the doorkeeper has nothing else to send.
    ouvindo: Receiver<()>,
    /// In the place of the closed services that listen on a file: (`anna`'s, the real one).
    pub falsos: Vec<(PathBuf, PathBuf)>,
}

impl Ponte {
    /// The bridge, what goes inside as standard input, and what the doorkeeper gets as arguments. `a_vista`: does this file stay in sight
    /// in there? `pasta` is of this user alone.
    pub fn nova(abertas: &Portas, raiz: &Path, a_vista: impl Fn(&Path) -> bool, pasta: &Path) -> io::Result<(Self, OwnedFd, Vec<OsString>)> {
        let (fora, dentro) = socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None)?;
        let onde: Vec<Onde> = servicos().into_iter().collect();
        let args = onde.iter().map(|o| o.to_string().into()).collect();
        let aberta = |o: &Onde| match abertas {
            Portas::Todas => true,
            Portas::So(nomes) => nomes.contains(&o.nome()),
        };
        let lista: Vec<(Onde, bool)> = onde.into_iter().map(|o| (o.clone(), aberta(&o))).collect();
        let servindo = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().thread_name("anna-ponte").build()?;
        let tarefas = servindo.handle().clone();
        // From here on an error drops it the way it can be dropped (`Drop`).
        let (ate_o_fim, ouvindo) = channel();
        let mut ponte = Self { servindo: Some(servindo), visto: Arc::default(), ouvindo, falsos: Vec::new() };
        for real in soquetes_em_arquivo(raiz).into_iter().filter(|p| a_vista(p) && !aberta(&Onde::Arquivo(p.clone()))) {
            ponte.cobrir(&tarefas, real, pasta)?;
        }
        let ver = ponte.visto.clone();
        tarefas.spawn_blocking(move || {
            let _ate_o_fim: Sender<()> = ate_o_fim;
            while let Some((i, arquivo)) = receber(&fora) {
                ver.comecou.store(true, Ordering::Relaxed);
                match lista.get(i).cloned() {
                    Some((onde, aberta)) => {
                        if let Ok(ouvinte) = onde.ouvinte(arquivo) {
                            tokio::spawn(atender(ouvinte, onde, aberta, ver.clone()));
                        }
                    }
                    None => ver.contadores.lock().unwrap_or_else(|e| e.into_inner()).push(arquivo.into()),
                }
            }
        });
        Ok((ponte, dentro, args))
    }

    /// A socket of `anna` for the place of this one.
    fn cobrir(&mut self, tarefas: &tokio::runtime::Handle, real: PathBuf, pasta: &Path) -> io::Result<()> {
        static N: AtomicU32 = AtomicU32::new(0);
        let nome = format!("{}-{}.sock", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let falso = pasta.join(&nome);
        let _ = std::fs::remove_file(&falso); // of an `anna` that had this number before, and was killed
        // The address of a socket fits 108 bytes, and a `TMPDIR` can be longer than that.
        let aqui = File::open(pasta)?;
        let ouvinte = std::os::unix::net::UnixListener::bind(format!("/proc/self/fd/{}/{nome}", aqui.as_raw_fd()))?;
        self.falsos.push((falso, real.clone()));
        let onde = Onde::Arquivo(real);
        let _dentro = tarefas.enter();
        tarefas.spawn(atender(onde.ouvinte(ouvinte.into())?, onde, false, self.visto.clone()));
        Ok(())
    }

    /// After bubblewrap ended: did the first program inside run? If not, neither did the command.
    pub fn comecou(&self) -> bool {
        let _ = self.ouvindo.recv_timeout(Duration::from_secs(5));
        self.visto.comecou.load(Ordering::Relaxed)
    }

    /// What the command tried and was closed: services of this machine, and whether it tried to leave it.
    pub fn tentou(&self) -> (BTreeSet<String>, bool) {
        let tentadas = self.visto.tentadas.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut contadores = self.visto.contadores.lock().unwrap_or_else(|e| e.into_inner());
        let saiu = contadores.iter_mut().any(|c| {
            let mut texto = String::new();
            c.rewind().is_ok() && c.read_to_string(&mut texto).is_ok() && tentou_sair(&texto)
        });
        (tentadas, saiu)
    }
}

impl Drop for Ponte {
    fn drop(&mut self) {
        for (falso, real) in &self.falsos {
            let _ = std::fs::remove_file(falso);
            // bubblewrap makes the place of a mount when it is missing. There was a socket here a moment ago, and its program would not start again.
            if real.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == 0 && m.mode() & 0o7777 == 0o444) {
                let _ = std::fs::remove_file(real);
            }
        }
        // Dropping it waits, which is not allowed inside another one.
        if let Some(r) = self.servindo.take() {
            r.shutdown_background();
        }
    }
}

async fn atender(ouvinte: Ouvinte, onde: Onde, aberta: bool, visto: Arc<Visto>) {
    loop {
        let Ok(mut dentro) = ouvinte.aceitar().await else {
            // No more open files, for one. The next try may find some.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        if !aberta {
            visto.tentadas.lock().unwrap_or_else(|e| e.into_inner()).insert(onde.nome());
            continue; // hangs up
        }
        let onde = onde.clone();
        tokio::spawn(async move {
            if let Ok(mut servico) = onde.ligar().await {
                let _ = copy_bidirectional(&mut dentro, &mut servico).await;
            }
        });
    }
}

/// In the counters of a network with no way out: something had no route, or asked for a name at a resolver of this machine
/// (`127.0.0.53`), which is not in there.
fn tentou_sair(contadores: &str) -> bool {
    let grupo = |nome: &str, campo: &str| {
        let mut linhas = contadores.lines().filter_map(|l| l.strip_prefix(nome)).map(|l| l.split_whitespace());
        let (Some(campos), Some(valores)) = (linhas.next(), linhas.next()) else { return false };
        campos.zip(valores).any(|(c, v)| c == campo && v != "0")
    };
    let v6 = |l: &str| l.strip_prefix("Ip6OutNoRoutes").is_some_and(|v| v.trim() != "0");
    grupo("Ip: ", "OutNoRoutes") || grupo("Udp: ", "NoPorts") || contadores.lines().any(v6)
}

/// A port that the system gives to whoever asks for any: tomorrow it is another program's.
pub fn passageira(nome: &str) -> bool {
    let faixa = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap_or_default();
    let mut limites = faixa.split_whitespace().filter_map(|n| n.parse::<u16>().ok());
    let (de, ate) = (limites.next().unwrap_or(32768), limites.next().unwrap_or(60999));
    nome.parse::<u16>().is_ok_and(|p| (de..=ate).contains(&p))
}

/// Where the doorkeeper is seen from inside: `/run` is a folder of the isolation's own.
pub const DENTRO: &str = "/run/anna";

/// This program, for the doorkeeper. An update may have replaced it while it runs.
pub fn programa() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?;
    let sem_marca = p.to_str().and_then(|s| s.strip_suffix(" (deleted)")).map(PathBuf::from);
    Some(sem_marca.unwrap_or(p)).filter(|p| Path::is_file(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both come from the kernel as text. A mistake here has no error: the service is not in the list, or nobody is told that the
    /// command wanted out.
    #[test]
    fn what_the_kernel_prints_is_read_right() {
        let linha = |local: &str, estado: &str| format!("   0: {local} 00000000:0000 {estado} 00000000:00000000 00:00000000 00000000  1000        0 4242 1 x\n");
        let v4 = ["titulo\n", &linha("0100007F:0CEB", "0A"), &linha("00000000:1F90", "0A"), &linha("0100007F:0CEB", "01")].concat();
        let v6 = ["titulo\n", &linha("0000000000000000FFFF00000100007F:1F91", "0A"), &linha("00000000000000000000000001000000:0CEB", "0A")].concat();
        let lidos: Vec<String> = ouvindo(&v4).iter().chain(&ouvindo(&v6)).map(|(a, conta, soquete)| format!("{a} {conta} {soquete}")).collect();
        if cfg!(target_endian = "little") {
            assert_eq!(lidos, ["127.0.0.1:3307 1000 4242", "0.0.0.0:8080 1000 4242", "127.0.0.1:8081 1000 4242", "[::1]:3307 1000 4242"]);
        }

        let snmp = |rota: u32, porta: u32| format!("Ip: Forwarding OutNoRoutes ReasmFails\nIp: 1 {rota} 0\nUdp: InDatagrams NoPorts\nUdp: 7 {porta}\n");
        assert!(!tentou_sair(&snmp(0, 0)));
        assert!(tentou_sair(&snmp(2, 0)) && tentou_sair(&snmp(0, 1)));
        assert!(tentou_sair("Ip6OutNoRoutes                  \t3\n") && !tentou_sair("Ip6OutNoRoutes                  \t0\n"));
    }
}
