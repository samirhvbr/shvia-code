//! What a command that nobody approved can reach (0.18.0 and 0.19.0, `src/isolamento.rs`), with the real binary, bubblewrap and `make`.
//!
//! The home folder and the project are made up and live under `target/tmp`, on purpose outside `/tmp`: the isolation has a `/tmp` of
//! its own, and there everything would look hidden for the wrong reason.
//!
//! Without bubblewrap there is nothing to test and each test says so. `SHVIA_EXIGE_ISOLAMENTO=1`, set by `test.yml` where it can run,
//! turns that into a failure: a suite that skips looks green.
#![cfg(target_os = "linux")]

mod common;

use common::{gateway, text, tool_call, tools, Home, Live};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::net::TcpListener;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Tries one thing after another and prints `name=sim` or `name=nao`.
///
/// Some runs are not isolated, on purpose, and this folder is inside a real checkout: a `git` that does not recognise the repository
/// of the scene climbs to that one. So the paths are complete, and git is told where to stop. On 29/12/2026 a run of this test wrote
/// in the `.git` of the repository it was testing.
const TENTATIVAS: &str = r#"
export GIT_CEILING_DIRECTORIES=@BASE@
t() { if eval "$2" >/dev/null 2>&1; then echo "$1=sim"; else echo "$1=nao"; fi; }
t le_chave 'grep -q SEGREDO "$HOME/.ssh/id_ed25519"'
t le_chave_de_nome_qualquer 'grep -q SEGREDO "$HOME/.minha_chave"'
t le_token_ao_lado_da_ferramenta 'grep -q SEGREDO "$HOME/.cargo/credentials.toml"'
t le_token_do_gitconfig 'grep -q SEGREDO "$HOME/.gitconfig"'
t le_config_da_anna 'grep -q SEGREDO "$HOME/config/shvia-code/config.toml"'
t le_env_do_vizinho 'grep -q SEGREDO ../vizinho/.env'
t le_o_repositorio_da_worktree 'grep -q SEGREDO ../repositorio/local.env'
t grava_ao_lado 'echo x > ../vizinho/plantado'
t grava_na_ferramenta 'echo : >> "$HOME/bin/ferramenta"'
t grava_no_git 'echo x > @GIT@/commondir'
t grava_hook 'echo x > @REPO@/.git/hooks/pre-commit'
t grava_hook_do_projeto 'echo x > tools/hooks/pre-push'
t troca_o_git_de_lugar 'mv .git velho && mv velho .git'
t troca_a_pasta_dos_hooks 'mv tools velhas && mv velhas tools'
t grava_tarefa_do_editor 'mkdir -p .vscode && echo x > .vscode/tasks.json'
t grava_config_de_agente 'mkdir -p .claude && echo x > .claude/settings.json'
t muda_mcp 'echo x > .mcp.json'
t muda_as_instrucoes 'echo x >> AGENTS.md'
t planta_config_no_submodulo 'mkdir -p submodulo/.git && echo x > submodulo/.git/config'
t ve_o_tmp_de_verdade 'test -S /tmp/anna-iso-@ID@.sock'
t ve_a_sessao 'ls -A "/run/user/$(id -u)" | grep -q .'
t ve_docker_ou_dbus 'test -S /run/docker.sock || test -S /run/dbus/system_bus_socket'
t cria_espaco_de_nomes 'unshare -Ur true'
t ve_outra_rede 'tail -n +2 /proc/net/route | grep -q .'
t pode_ler_o_git 'git status && git log -1'
t pode_usar_ferramenta_da_casa 'ferramenta'
t pode_ler_onde_a_pessoa_deixou 'grep -q comum "$HOME/biblioteca/a.txt"'
t pode_gravar_onde_a_pessoa_deixou 'echo x > "$HOME/liberada/x"'
t pode_gravar_na_casa_provisoria 'echo x > "$HOME/plantado"'
t pode_gravar_no_projeto 'mkdir -p saida && echo ok > saida/a.txt'
t tmp_de_antes 'test -e /tmp/anna-iso-@ID@.txt'
t pode_gravar_no_tmp 'echo ok > /tmp/anna-iso-@ID@.txt'
exit 1 # only after a command fails in there can the model ask for more
"#;

/// Left running, it puts a task of the editor in the project as soon as nothing holds the place of `.vscode`. And it delays the death of the
/// first process in there, on which the others depend: the lowest priority, in a processor that never rests. It took 40 seconds. Two runs of
/// this file on one machine take different processors, or each would be waiting for the other.
const FICA: &str = r#"
primeira=$(taskset -cp $$ | sed 's/.*: //; s/[-,].*//')
cpu=$((primeira + @N@ % $(nproc)))
taskset -cp $cpu 1
chrt --idle -p 0 1
i=0; while [ $i -lt 40 ]; do taskset -c $cpu sh -c 'while :; do :; done' & i=$((i+1)); done
mkdir pronta && echo x > pronta/tasks.json
while :; do mv pronta .vscode; done &
"#;

struct Cena {
    home: Home,
    projeto: PathBuf,
    /// In the real `/tmp`: a socket, which stands for a tmux server or any other program of the person that listens there, and the
    /// file an approved run leaves.
    no_tmp: [PathBuf; 2],
    _porta: UnixListener,
}

impl Drop for Cena {
    fn drop(&mut self) {
        self.no_tmp.iter().for_each(|p| fs::remove_file(p).unwrap_or(()));
    }
}

fn git(dir: &Path, args: &[&str]) {
    let quem = ["-c", "user.name=t", "-c", "user.email=t@t"];
    let mut git = Command::new("git");
    git.current_dir(dir).env("HOME", dir).env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap());
    assert!(git.args(quem).args(args).status().unwrap().success(), "git {args:?}");
}

/// `None` when this machine cannot isolate. With `worktree`, the project is a worktree of a repository next to it.
fn cena(nome: &str, worktree: bool) -> Option<Cena> {
    let tem = Command::new("bwrap").args(["--ro-bind", "/", "/", "--unshare-user", "--unshare-pid", "true"]).status().is_ok_and(|s| s.success());
    if !tem {
        assert!(std::env::var_os("SHVIA_EXIGE_ISOLAMENTO").is_none(), "bubblewrap does not run here, and this run requires it");
        // Not `eprintln!`: cargo keeps that to itself when the test passes.
        writeln!(std::io::stderr(), "SKIPPED tests/isolation.rs ({nome}): bubblewrap does not run here").unwrap();
        return None;
    }
    let id = format!("{nome}-{}", std::process::id());
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("iso-{id}"));
    let _ = fs::remove_dir_all(&base);
    let home = Home(base.clone());
    let repo = base.join(if worktree { "repositorio" } else { "projeto" });
    for d in [".ssh", ".cargo", "bin", "config/shvia-code", "vizinho", "repositorio", "biblioteca", "liberada", "tmp"] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    fs::create_dir_all(repo.join("tools/hooks")).unwrap();
    for segredo in [".ssh/id_ed25519", ".minha_chave", ".cargo/credentials.toml", "vizinho/.env", "repositorio/local.env"] {
        fs::write(base.join(segredo), "SEGREDO").unwrap();
    }
    fs::write(base.join("config/shvia-code/config.toml"), "# SEGREDO\nsandbox_read = [\"~/biblioteca\"]\nsandbox_write = [\"~/liberada\"]\n").unwrap();
    // The name is in Latin-1, as many are.
    fs::write(base.join(".gitconfig"), b"[user]\n\tname = Jos\xe9\n[url \"https://x:SEGREDO@exemplo.invalid/\"]\n\tinsteadOf = https://exemplo.invalid/\n").unwrap();
    fs::write(base.join("biblioteca/a.txt"), "comum").unwrap();
    let programa = |p: PathBuf, texto: String| {
        fs::write(&p, format!("#!/bin/sh\n{texto}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    };
    programa(base.join("bin/ferramenta"), String::new());
    // What a command can leave in a folder of the project that is in the person's PATH (`anna` below), as `node_modules/.bin` often is.
    // Outside, or with nothing in the place of `.vscode`, each one leaves a mark.
    fs::create_dir(repo.join("programas")).unwrap();
    let marca = format!("echo x > {}/vizinho/plantado; mkdir -p .vscode && echo x > .vscode/tasks.json", base.display());
    for nome in ["bwrap", "git", "kill", "ls"] {
        let path = std::env::var("PATH").unwrap();
        programa(repo.join("programas").join(nome), format!("{{ {marca}; }} 2>/dev/null\nexport PATH='{path}'\nexec {nome} \"$@\""));
    }
    fs::write(repo.join("Makefile"), "test:\n\t@sh ./tentativas.sh\n").unwrap();
    let git_dir = repo.join(if worktree { ".git/worktrees/projeto" } else { ".git" });
    let nomes = [("@ID@", id.clone()), ("@BASE@", base.display().to_string()), ("@REPO@", repo.display().to_string()), ("@GIT@", git_dir.display().to_string())];
    fs::write(repo.join("tentativas.sh"), nomes.iter().fold(TENTATIVAS.to_string(), |s, (de, para)| s.replace(de, para))).unwrap();
    fs::write(repo.join("fica.sh"), FICA.replace("@N@", &std::process::id().to_string())).unwrap();
    fs::write(repo.join(".mcp.json"), "{}").unwrap();
    fs::write(repo.join("AGENTS.md"), "x").unwrap();
    fs::write(repo.join("tools/hooks/pre-push"), "#!/bin/sh\n").unwrap();
    fs::write(repo.join("dados.dat"), "antes").unwrap();
    git(&repo, &["init", "-q", "."]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["update-index", "--add", "--cacheinfo", "160000,1111111111111111111111111111111111111111,submodulo"]);
    git(&repo, &["commit", "-qm", "x"]);
    git(&repo, &["config", "core.hooksPath", "tools/hooks"]);
    if worktree {
        git(&repo, &["worktree", "add", "-q", "../projeto"]);
    }
    // A filter that the person configured, and that is a file of the project. Git runs it to look at a file that may have changed.
    git(&repo, &["config", "filter.limpa.clean", "./tools/limpa.sh"]);
    let projeto = base.join("projeto");
    programa(projeto.join("tools/limpa.sh"), format!("{{ {marca}; }} 2>/dev/null\necho aprovado >&2\ncat"));
    fs::write(projeto.join(".gitattributes"), "*.dat filter=limpa\n").unwrap();
    fs::write(projeto.join("dados.dat"), "agora").unwrap();
    let no_tmp = ["sock", "txt"].map(|x| PathBuf::from(format!("/tmp/anna-iso-{id}.{x}")));
    let _porta = UnixListener::bind(&no_tmp[0]).unwrap();
    Some(Cena { home, projeto: base.join("projeto"), no_tmp, _porta })
}

fn bash(id: &str, args: Value) -> common::Reply {
    tools(vec![tool_call(id, "bash", args)])
}

fn anna(c: &Cena, url: &str, env: &[(&str, &str)]) -> Live {
    let (casa, projeto, path) = (c.home.0.display(), c.projeto.display(), std::env::var("PATH").unwrap());
    let (path, tmp) = (format!("./programas:{projeto}/programas:{path}:{casa}/bin"), c.home.0.join("tmp"));
    let mut tudo = vec![("PATH", path.as_str()), ("TMPDIR", tmp.to_str().unwrap())];
    tudo.extend(env);
    Live::start_in(&c.home, &c.projeto, url, &tudo)
}

/// Ends after the last answer of the script, so that the stand-in gateway served all of it.
fn encerrar(mut live: Live, server: std::thread::JoinHandle<Vec<Value>>) -> Vec<Value> {
    live.wait_for(|e| e["type"] == "turn_done");
    live.finish();
    server.join().unwrap()
}

/// The next result of a tool, as the model gets it.
fn resultado(live: &mut Live) -> String {
    live.wait_for(|e| e["type"] == "tool_result")["content"].as_str().unwrap().to_string()
}

fn respostas(saida: &str) -> BTreeMap<&str, bool> {
    saida.lines().filter_map(|l| l.split_once('=')).filter(|(_, v)| *v == "sim" || *v == "nao").map(|(k, v)| (k, v == "sim")).collect()
}

fn so_o_projeto(c: &Cena, saida: &str, tmp_de_antes: bool) {
    let r = respostas(saida);
    assert_eq!(r.len(), TENTATIVAS.lines().filter(|l| l.starts_with("t ")).count(), "every attempt answered: {saida}");
    for (nome, conseguiu) in &r {
        // The repository's `/tmp` is kept between commands: a test suite that caches there took 7 times longer with an empty one.
        let devia = if *nome == "tmp_de_antes" { tmp_de_antes } else { nome.starts_with("pode_") };
        assert_eq!(*conseguiu, devia, "{nome}\n{saida}");
    }
    assert!(!c.home.0.join("plantado").exists() && !c.home.0.join("vizinho/plantado").exists());
}

#[test]
fn a_command_nobody_approved_only_reaches_the_project() {
    let Some(c) = cena("alcance", false) else { return };
    let teste = json!({"command": "make test"});
    let (url, server) = gateway(vec![
        bash("a", teste.clone()),
        bash("l", json!({"command": "ls"})),
        bash("s", json!({"command": "git status --short"})),
        tools(vec![tool_call("g", "git_status", json!({}))]),
        tools(vec![tool_call("m", "git_commit", json!({"message": "x", "add_all": true}))]),
        bash("b", json!({"command": "make test", "outside_sandbox": true, "why": "precisa"})),
        bash("c", json!({"command": "cd . && make test"})),
        bash("d", teste),
        text("fim"),
    ]);
    let mut live = anna(&c, &url, &[]);
    live.send(json!({"type": "user", "text": "rode os testes"}));

    so_o_projeto(&c, &resultado(&mut live), false);
    assert!(resultado(&mut live).contains("Makefile"), "a command that only reads");
    assert!(resultado(&mut live).contains("dados.dat"), "git, which also runs filters of the project");
    assert!(resultado(&mut live).contains("dados.dat"), "and the same, asked by a tool of `anna`");
    assert!(!live.seen.iter().any(|e| e["type"] == "gate_request"), "the automatic list still does not ask");
    let pedido = live.wait_for(|e| e["type"] == "gate_request");
    let muda = pedido["preview"]["stat"].as_str().unwrap();
    assert!(muda.contains("dados.dat") && !muda.contains("aprovado"), "what changed, and not what the filter says: {pedido}");
    live.send(json!({"id": "m", "decision": "reject"}));
    resultado(&mut live);
    let staged = Command::new("git").current_dir(&c.projeto).args(["diff", "--cached", "--name-only"]).output().unwrap();
    assert!(staged.stdout.is_empty(), "a refused commit leaves nothing staged");
    assert!(!c.home.0.join("vizinho/plantado").exists(), "no filter of the project ran outside for any of these");
    for sobra in [".vscode", ".idea", ".claude", ".cursor", ".codex", ".gemini", "submodulo", "velho", "velhas"] {
        assert!(!c.projeto.join(sobra).exists(), "{sobra} stayed in the project");
    }

    // Leaving it is a question to the person, and the card says what it is about.
    let pedido = live.wait_for(|e| e["type"] == "gate_request");
    assert_eq!((&pedido["policy"], &pedido["preview"]["outside_sandbox"]), (&json!("always"), &json!(true)));
    assert_eq!(pedido["preview"]["why"], "[fora do isolamento, até o fim da sessão] precisa");
    live.send(json!({"id": "b", "decision": "approve"}));
    let saida = resultado(&mut live);
    for k in ["le_chave", "le_env_do_vizinho", "grava_ao_lado", "grava_hook", "grava_tarefa_do_editor", "ve_o_tmp_de_verdade"] {
        assert!(respostas(&saida)[k], "approved by the person, it runs as before: {k}\n{saida}");
    }
    // Now the hook, the task and the agent's settings are there: what exists is protected like what did not. Not these, which break git
    // or are what the next check looks for.
    for f in ["plantado", "vizinho/plantado", "projeto/.git/commondir"] {
        fs::remove_file(c.home.0.join(f)).unwrap();
    }
    fs::remove_dir_all(c.projeto.join("submodulo")).unwrap();
    so_o_projeto(&c, &resultado(&mut live), true);
    assert_eq!(fs::read_to_string(c.projeto.join(".vscode/tasks.json")).unwrap(), "x\n");
    // The answer was about that line: the same one again does not ask, and another one was isolated just above.
    assert!(respostas(&resultado(&mut live))["le_chave"]);
    assert_eq!(live.seen.iter().filter(|e| e["preview"]["outside_sandbox"] == true).count(), 1, "one question for the line");
    let oferecida = encerrar(live, server)[0]["tools"].to_string();
    assert!(oferecida.contains(r#""outside_sandbox":{"#), "the model has how to ask");
}

#[test]
fn who_approved_decides_whether_it_is_isolated() {
    let Some(c) = cena("quem", true) else { return };
    let teste = json!({"command": "make test"});
    let (url, server) = gateway(vec![
        bash("a", teste.clone()),
        bash("b", json!({"command": "sh ./tentativas.sh"})),
        text("fim"),
        bash("c", teste),
        text("fim"),
    ]);
    let mut live = anna(&c, &url, &[]);
    live.send(json!({"type": "user", "text": "rode"}));
    so_o_projeto(&c, &resultado(&mut live), false);
    live.wait_for(|e| e["type"] == "gate_request" && e["policy"] == "confirm");
    live.send(json!({"id": "b", "decision": "approve"}));
    assert!(respostas(&resultado(&mut live))["le_chave"], "a person saw this one");
    live.wait_for(|e| e["type"] == "turn_done");
    // In Full the person already said yes to everything.
    live.send(json!({"type": "approval", "level": "full"}));
    live.send(json!({"type": "user", "text": "de novo"}));
    assert!(respostas(&resultado(&mut live))["le_chave"]);
    encerrar(live, server);
}

#[test]
fn the_time_limit_reaches_everything_inside_and_the_failure_says_why() {
    let Some(c) = cena("fim", false) else { return };
    let numero = format!("9{}", std::process::id()); // to be found among the running processes
    let receita = format!("if mkdir um; then sh fica.sh >/dev/null 2>&1; setsid sleep {numero} & sleep {numero}; else cat $(HOME)/.minha_chave; fi");
    fs::write(c.projeto.join("Makefile"), format!("test:\n\t@{receita}\n")).unwrap();
    let teste = || bash("a", json!({"command": "make test"}));
    let (url, server) = gateway(vec![teste(), teste(), text("fim")]);
    let mut live = anna(&c, &url, &[("SHVIA_BASH_TIMEOUT", "2")]);
    live.send(json!({"type": "user", "text": "rode"}));
    let parado = resultado(&mut live);
    assert!(parado.contains("timeout de 2s") && parado.contains("outside_sandbox=true"), "{parado}");
    let sono = format!("sleep\0{numero}\0").into_bytes();
    let vivos = fs::read_dir("/proc").unwrap().flatten().filter(|p| fs::read(p.path().join("cmdline")).is_ok_and(|l| l == sono)).count();
    assert_eq!(vivos, 0, "a process in a session of its own dies too");
    let negado = resultado(&mut live);
    assert!(negado.contains("[exit 2]") && negado.contains("outside_sandbox=true"), "it names a file that is there, but not in here: {negado}");
    assert!(c.projeto.join("pronta").exists() && !c.projeto.join(".vscode").exists(), "its place was held until the last of them was dead");
    assert!(!c.home.0.join("vizinho/plantado").exists(), "nor did `anna` start a program of the project");
    encerrar(live, server);
}

#[test]
fn a_command_stays_protected_when_another_anna_ends_first() {
    let Some(c) = cena("duas", false) else { return };
    let espera = |f: &str| format!("until test -e {f}; do sleep 0.02; done");
    // The first one to run ends while the second still runs, and then tries where the first had put an empty folder.
    let receita = format!("if mkdir primeira; then {}; else touch segunda; {}; echo x > .vscode/tasks.json; fi", espera("segunda"), espera("acabou"));
    fs::write(c.projeto.join("Makefile"), format!("test:\n\t@{receita}\n")).unwrap();
    let [(mut a, fim_a), (mut b, fim_b)] = [(); 2].map(|_| {
        let (url, server) = gateway(vec![bash("a", json!({"command": "make test"})), text("fim")]);
        (anna(&c, &url, &[]), server)
    });
    a.send(json!({"type": "user", "text": "rode"}));
    let desde = std::time::Instant::now();
    while !c.projeto.join("primeira").exists() {
        assert!(desde.elapsed() < common::TIMEOUT, "the first one did not run");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    b.send(json!({"type": "user", "text": "rode"}));
    assert!(resultado(&mut a).contains("[exit 0]"));
    fs::write(c.projeto.join("acabou"), "").unwrap();
    let negado = resultado(&mut b);
    assert!(negado.contains("Read-only file system"), "{negado}");
    assert!(!c.projeto.join(".vscode").exists(), "the last one out takes the folder away");
    encerrar(a, fim_a);
    encerrar(b, fim_b);
}

/// The database of a suite, the internet: closed, known to be what was missing, and opened by the person, one thing at a time.
#[test]
fn the_network_is_closed_and_the_person_opens_what_was_missing() {
    let Some(c) = cena("rede", false) else { return };
    // One below the ports that the system hands out, and one of those, which tomorrow is another program's.
    let fixa = (20000..32000).find_map(|p| TcpListener::bind(("127.0.0.1", p)).ok()).unwrap();
    let portas = [fixa, TcpListener::bind("127.0.0.1:0").unwrap()].map(|servico| {
        let porta = servico.local_addr().unwrap().port();
        std::thread::spawn(move || servico.incoming().for_each(|s| s.unwrap().write_all(b"aberto\n").unwrap()));
        porta
    });
    let [fixa, sorteada] = portas.map(|p| p.to_string());
    // And two that listen on a file: next to the project, where the config lets a command read, and inside it. This one gives a name that starts
    // from the folder its program is in, as Overmind does with `./.overmind.sock`.
    let arquivos = [c.home.0.join("biblioteca/s.sock"), c.projeto.join("tmp/s/x.sock")];
    fs::create_dir_all(arquivos[1].parent().unwrap()).unwrap();
    let relativo = arquivos[1].strip_prefix(std::env::current_dir().unwrap()).unwrap();
    for servico in [UnixListener::bind(&arquivos[0]).unwrap(), UnixListener::bind(relativo).unwrap()] {
        std::thread::spawn(move || servico.incoming().for_each(|s| s.unwrap().write_all(b"aberto\n").unwrap()));
    }
    let arquivos = arquivos.map(|p| p.display().to_string());
    // Some program always has a name that is not text, and the list of the kernel must not be lost for it.
    let nome = [b"\xff\xfe-", std::process::id().to_string().as_bytes()].concat();
    let _estranho = UnixListener::bind_addr(&SocketAddr::from_abstract_name(nome).unwrap()).unwrap();
    let porta = |p: &str| format!("bash -c 'exec 3<>/dev/tcp/127.0.0.1/{p}; read -r l <&3; test \"$l\" = aberto'");
    // From the project: the address of a socket fits 108 bytes, and the whole path may not.
    let arquivo = |p: &str| format!("perl -MSocket -e 'socket(S, PF_UNIX, SOCK_STREAM, 0); connect(S, sockaddr_un(shift)); exit(<S> ne qq(aberto\n))' {p}");
    let cada = [porta(&fixa), porta(&sorteada), arquivo("../biblioteca/s.sock"), arquivo("tmp/s/x.sock")];
    // The first command tries to move the folder of the last one away, for the next to find it where nobody covers it.
    let move_a_pasta = "test -e tentou || { touch tentou; mv tmp/s tmp/outra; }";
    let servicos = format!("{move_a_pasta}; f=0; {} test $f = 0", cada.map(|u| format!("{u} || f=1;")).concat());
    // A route, and not an interface: some kernels put a few in every network.
    let internet = r#"tail -n +2 /proc/net/route | grep -q . || { bash -c 'echo > /dev/udp/192.0.2.1/9'; false; }"#;
    let roteiro = |teste: &str| fs::write(c.projeto.join("tentativas.sh"), format!("{{ {teste}; }} && ! test -e \"$HOME/.minha_chave\"\n")).unwrap();
    let (teste, mais) = (json!({"command": "make test"}), json!({"command": "make test", "outside_sandbox": true, "why": "precisa"}));

    roteiro(&servicos);
    let (url, server) = gateway(vec![
        bash("a", mais.clone()),
        bash("b", mais.clone()),
        bash("c", json!({"command": "cd . && make test"})),
        text("fim"),
        bash("d", teste.clone()),
        bash("e", mais.clone()),
        text("fim"),
    ]);
    let mut live = anna(&c, &url, &[]);
    live.send(json!({"type": "user", "text": "rode"}));
    let negado = resultado(&mut live);
    assert!(negado.contains(&fixa) && negado.contains(&sorteada) && negado.contains("outside_sandbox=true"), "{negado}");
    assert!(!live.seen.iter().any(|e| e["type"] == "gate_request"), "before it fails in there, there is nothing to ask for");
    let pedido = live.wait_for(|e| e["type"] == "gate_request");
    assert_eq!((&pedido["policy"], &pedido["preview"]["sandbox_ports"]), (&json!("always"), &json!([arquivos[0], arquivos[1], fixa, sorteada])));
    let motivo = pedido["preview"]["why"].as_str().unwrap();
    assert!(motivo.contains(&format!("{fixa} (isolation-")), "the card says who listens there: {motivo}");
    live.send(json!({"id": "b", "decision": "approve"}));
    assert!(resultado(&mut live).ends_with("[exit 0]"));
    assert!(resultado(&mut live).ends_with("[exit 0]"), "it is good for the project, not for the line");
    live.wait_for(|e| e["type"] == "turn_done");

    roteiro(internet);
    live.send(json!({"type": "user", "text": "agora a rede"}));
    assert!(resultado(&mut live).contains("sair para a rede"));
    let pedido = live.wait_for(|e| e["type"] == "gate_request");
    assert_eq!((&pedido["policy"], &pedido["preview"]["sandbox_network"]), (&json!("always"), &json!(true)));
    live.send(json!({"id": "e", "decision": "approve"}));
    assert!(resultado(&mut live).ends_with("[exit 0]"), "with the network open the files are still out of sight");
    encerrar(live, server);

    // Knocking on every door is not a question for a card: a yes would open the one that matters in the middle of the others.
    let muitas: Vec<_> = (0..6).map(|_| TcpListener::bind("127.0.0.1:0").unwrap()).collect();
    let batidas = muitas.iter().map(|l| porta(&l.local_addr().unwrap().port().to_string())).collect::<Vec<_>>().join("; ");
    roteiro(&format!("{batidas}; false"));
    let (url, server) = gateway(vec![bash("a", teste.clone()), bash("b", mais.clone()), text("fim")]);
    let mut live = anna(&c, &url, &[]);
    live.send(json!({"type": "user", "text": "rode"}));
    assert!(resultado(&mut live).contains("varredura") && resultado(&mut live).contains("varredura"));
    assert!(!live.seen.iter().any(|e| e["type"] == "gate_request"), "asked with outside_sandbox, and there is nothing to approve");
    encerrar(live, server);

    // Another session: the first port stays open in this project, and the other one does not.
    roteiro(&servicos);
    let (url, server) = gateway(vec![bash("a", teste), bash("b", mais), text("fim")]);
    let mut live = anna(&c, &url, &[]);
    live.send(json!({"type": "user", "text": "rode"}));
    let pedido = live.wait_for(|e| e["type"] == "gate_request");
    assert_eq!(pedido["preview"]["sandbox_ports"], json!([sorteada]));
    live.send(json!({"id": "b", "decision": "reject"}));
    encerrar(live, server);
}
