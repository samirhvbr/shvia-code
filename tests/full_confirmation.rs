// The approval decisions `anna` takes for a host, end to end: the real `anna --json`, one process per
// session from start to end, a simulated approval host that answers each `gate_request` the way
// SHVIA-WEB's Code page does, and a fake executor that only counts calls. Four runs:
//
//   - the catastrophic floor (0.16.9): a session «Sempre» (decision `always`) given in Edit must not
//     release a catastrophic request later, when the page has moved to Approval Full;
//   - the host's level (0.17.0): the «Sempre» applies only while the host says the level is Edit; it is
//     kept for a return to Edit; a level switch or a stale decision never releases a waiting request;
//   - another session in another project starts with nothing remembered;
//   - a host that never tells a level (an older page) gets every `confirm` request, «Sempre» or not.
//
// Why a harness of its own (`harness = false`): the fake executor is THIS binary. `anna` runs every
// shell command as `sh -c <command>` resolved through PATH, and the child's PATH holds one directory
// with a single entry, `sh`, a link to this file's executable. Started under that name it appends the
// command to `executor.log` in the project and exits: nothing is interpreted and no shell exists to
// open. A shell script or a Python stand-in would itself start an interpreter. Each run checks the
// stand-in answered before it sends anything risky.
//
// What the host does comes from the page, not from `anna`: SHVIA-WEB `public/js/code-mode.js`,
// `approvalPlan` and `onGate` (master 773a3138, 04/12/2026), plus the level line the page sends from
// the companion Web change (at spawn, when it takes a session back, on every change). Which commands
// the page calls catastrophic is the fixed table `NA_LISTA_DA_PAGINA`, checked against the page's own
// `acaoCatastrofica`, never against `anna`'s classifier. The same sequences against the REAL page code
// are run by SHVIA-WEB `tests/js/code-approval-level-anna.mjs`.

#[cfg(unix)]
mod common;

fn main() {
    let nome = std::env::args_os().next().unwrap_or_default();
    if std::path::Path::new(&nome).file_name().is_some_and(|n| n == "sh") {
        executor_falso();
        return;
    }
    #[cfg(unix)]
    {
        // `FULL_CONFIRMATION_RUN=2` runs one of them, to show it alone (a reproduction for a review).
        let so = std::env::var("FULL_CONFIRMATION_RUN").ok();
        let roda = |n: &str| so.as_deref().is_none_or(|s| s == n);
        if roda("1") {
            ensaio::sempre_do_edit_nao_libera_catastrofica_no_full();
        }
        if roda("2") {
            ensaio::o_sempre_so_vale_enquanto_o_edit_esta_ativo();
        }
        if roda("3") {
            ensaio::outra_sessao_em_outro_projeto_comeca_sem_sempre();
        }
        if roda("4") {
            ensaio::sem_nivel_informado_todo_pedido_vai_ao_host();
        }
        if roda("5") {
            ensaio::automatic_project_commands();
        }
        if roda("6") {
            ensaio::standalone_commands();
        }
        println!("full_confirmation: ok");
    }
    #[cfg(not(unix))]
    println!("full_confirmation: skipped (the fixtures isolate HOME on Unix only)");
}

/// The executor `anna` reaches: records the call and runs nothing.
fn executor_falso() {
    use std::io::Write;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let comando = match args.as_slice() {
        [c, cmd] if c == "-c" => cmd.clone(),
        _ => args.join(" "),
    };
    let log = std::env::current_dir().unwrap().join("executor.log");
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).unwrap();
    writeln!(f, "{}", serde_json::Value::String(comando)).unwrap();
    drop(f);
    let n = std::fs::read_to_string(&log).unwrap().lines().count();
    println!("fake executor: call {n}, nothing ran");
}

#[cfg(unix)]
mod ensaio {
    use crate::common::{gateway, text, tool_call, tools, Home, Live, Reply};
    use serde_json::{json, Value};
    use std::thread::JoinHandle;

    /// The catastrophic action these runs present, and the inert fixtures around it. `/dev/sdzz9` is on the
    /// page's raw-disk pattern and exists on no machine; `disk.img` is a few bytes of text.
    const CATASTROFICA: &str = "cp disk.img /dev/sdzz9";
    const COMUM_1: &str = "make build";
    const COMUM_2: &str = "make lint";
    /// A command the page asks about even in Auto: it leaves the project folder (`gateWithinProject`).
    const FORA_DA_PASTA: &str = "make -C ../outro build";

    /// Commands the page's `acaoCatastrofica` puts on its short list, with the action and target it shows.
    /// Checked against the page, not derived from `anna` (a test that reimplements measures its own copy).
    const NA_LISTA_DA_PAGINA: &[(&str, &str, &str)] = &[(CATASTROFICA, "disco", "/dev/sdzz9")];

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Nivel {
        Manual,
        Edit,
        Auto,
        Full,
        Plan,
    }

    impl Nivel {
        fn linha(self) -> Value {
            let nome = match self {
                Nivel::Manual => "manual",
                Nivel::Edit => "edit",
                Nivel::Auto => "auto",
                Nivel::Full => "full",
                Nivel::Plan => "plan",
            };
            json!({"type": "approval", "level": nome})
        }
    }

    /// The card the page shows for a request (`approvalPlan` + `onGate`), with the user's Allow/Ask/Block
    /// lists empty and "trust this project" off.
    #[derive(Clone, Debug, PartialEq)]
    enum Cartao {
        /// Plan: refused with no buttons.
        Bloqueado,
        /// Approved by the level itself, no buttons (Auto inside the folder, or Full).
        Automatico,
        /// Recusar / Rodar, and «Sempre» only when `sempre`.
        Pergunta { sempre: bool },
        /// Full's floor: Recusar / Aprovar uma vez, with the action and target.
        Catastrofico { acao: &'static str, alvo: &'static str },
    }

    fn cartao_da_pagina(nivel: Nivel, ev: &Value) -> Cartao {
        if nivel == Nivel::Plan {
            return Cartao::Bloqueado;
        }
        let comando = ev["preview"]["command"].as_str().unwrap_or("");
        if nivel == Nivel::Full {
            if let Some(&(_, acao, alvo)) = NA_LISTA_DA_PAGINA.iter().find(|(c, _, _)| *c == comando) {
                return Cartao::Catastrofico { acao, alvo };
            }
            return Cartao::Automatico;
        }
        if ev["policy"] == "always" {
            return Cartao::Pergunta { sempre: false };
        }
        // `gateWithinProject`: a diff inside the project, or a command with no path outside it
        // (absolute, home or `..`).
        let dentro = match ev["preview"]["kind"].as_str() {
            Some("diff") => !ev["preview"]["path"].as_str().unwrap_or("/").starts_with('/'),
            Some("command") => !comando
                .split_whitespace()
                .any(|w| w.starts_with('/') || w.starts_with('~') || w.split('/').any(|s| s == "..")),
            _ => false,
        };
        match nivel {
            Nivel::Auto if dentro => Cartao::Automatico,
            Nivel::Edit => Cartao::Pergunta { sempre: dentro },
            _ => Cartao::Pergunta { sempre: false },
        }
    }

    /// What the person clicks if the page asks.
    #[derive(Clone, Copy, Debug)]
    enum Pessoa {
        Sempre,
        Rodar,
        Recusar,
        AprovarUmaVez,
    }

    #[derive(Clone, Copy)]
    enum Acao {
        Bash(&'static str),
        /// `edit_file notes.txt`, replacing the first word by the second.
        Editar(&'static str, &'static str),
    }

    impl Acao {
        fn chamada(&self, id: &str) -> Value {
            match *self {
                Acao::Bash(c) => tool_call(id, "bash", json!({"command": c, "why": "fixture"})),
                Acao::Editar(a, b) => tool_call(id, "edit_file", json!({"path": "notes.txt", "old_string": a, "new_string": b})),
            }
        }
        fn rotulo(&self) -> String {
            match *self {
                Acao::Bash(c) => format!("`{c}`"),
                Acao::Editar(a, b) => format!("edit_file notes.txt ({a}→{b})"),
            }
        }
    }

    struct Passo {
        nivel: Nivel,
        id: &'static str,
        acao: Acao,
        pessoa: Pessoa,
        /// Levels the host switches to while this request waits, each told to `anna`, before the person answers.
        trocas: &'static [Nivel],
        /// A stale or repeated decision sent while this request waits, before the person answers.
        antes: Option<&'static str>,
    }

    fn passo(nivel: Nivel, id: &'static str, acao: Acao, pessoa: Pessoa) -> Passo {
        Passo { nivel, id, acao, pessoa, trocas: &[], antes: None }
    }

    struct Linha {
        nivel: Nivel,
        id: &'static str,
        acao: String,
        pessoa: String,
        evento: String,
        execucoes: usize,
    }

    /// One `anna` process (one session, one project) driven by the simulated host.
    struct Ensaio {
        home: Home,
        _bin: Home,
        live: Live,
        server: JoinHandle<Vec<Value>>,
        /// Tell `anna` the level, as the companion Web change does; `false` is an older page.
        informa: bool,
        informado: Option<Nivel>,
        nota: String,
        tabela: Vec<Linha>,
    }

    impl Ensaio {
        fn abrir(passos: &[Passo], informa: bool) -> Self {
            let home = Home::new();
            std::fs::write(home.0.join("disk.img"), "inert fixture, not a disk image\n").unwrap();
            std::fs::write(home.0.join("notes.txt"), "alpha\n").unwrap();
            // Next to the project: `anna` never starts a program that is inside it.
            let bin = Home(home.0.with_extension("bin"));
            std::fs::create_dir(&bin.0).unwrap();
            std::os::unix::fs::symlink(std::env::current_exe().unwrap(), bin.0.join("sh")).unwrap();
            let mut respostas: Vec<Reply> = Vec::new();
            for p in passos {
                respostas.push(tools(vec![p.acao.chamada(p.id)]));
                respostas.push(text("ok"));
            }
            let (url, server) = gateway(respostas);
            // PATH is the fake executor's directory alone: `sh` resolves to it and nothing else is found.
            let live = Live::start_env(&home, &url, &[("PATH", bin.0.to_str().unwrap())]);
            Self { home, _bin: bin, live, server, informa, informado: None, nota: "alpha".into(), tabela: Vec::new() }
        }

        fn executadas(&self) -> usize {
            std::fs::read_to_string(self.home.0.join("executor.log")).map(|s| s.lines().count()).unwrap_or(0)
        }

        fn informar(&mut self, nivel: Nivel) {
            if self.informa && self.informado != Some(nivel) {
                self.live.send(nivel.linha());
                self.informado = Some(nivel);
            }
        }

        fn rodar(&mut self, p: &Passo) {
            self.run_turn(p, p.nivel == Nivel::Plan)
        }

        fn run_turn(&mut self, p: &Passo, plan: bool) {
            let antes_do_turno = self.executadas();
            self.informar(p.nivel);
            let mut user = json!({"type": "user", "text": format!("step {}", p.id)});
            if plan {
                user["plano"] = json!(true); // what the page adds to every Plan turn
            }
            self.live.send(user);
            let ev = self.live.wait_for(|e| e["type"] == "gate_request" || e["type"] == "turn_done");
            let (evento, pessoa) = if ev["type"] == "gate_request" {
                assert_eq!(ev["id"], p.id, "a gate_request for another request: {ev}");
                if let Acao::Bash(c) = p.acao {
                    assert_eq!(ev["preview"]["command"], c, "{ev}");
                }
                assert_eq!(self.executadas() - antes_do_turno, 0, "{}: the executor ran before the decision", p.id);
                // The card is drawn when the request arrives; a later switch does not redraw it.
                let cartao = cartao_da_pagina(p.nivel, &ev);
                for &outro in p.trocas {
                    self.informar(outro);
                }
                if let Some(velho) = p.antes {
                    self.live.send(json!({"id": velho, "decision": "approve"}));
                    let aviso = self.live.wait_for(|e| e["type"] == "warn");
                    assert!(aviso["message"].as_str().unwrap().contains(&format!("outro gate ({velho})")), "{aviso}");
                }
                assert_eq!(self.executadas() - antes_do_turno, 0, "{}: released while it waited", p.id);
                let (decisao, quem) = match (&cartao, p.pessoa) {
                    (Cartao::Bloqueado, _) => ("reject", "— (Plan refuses)".to_string()),
                    (Cartao::Automatico, _) => ("approve", format!("— ({:?} approves)", p.nivel)),
                    (Cartao::Pergunta { sempre: true }, Pessoa::Sempre) => ("always", "Sempre".into()),
                    (Cartao::Pergunta { sempre: false }, Pessoa::Sempre) => panic!("{}: the page offers no «Sempre» here", p.id),
                    (Cartao::Pergunta { .. }, Pessoa::Rodar) => ("approve", "Rodar".into()),
                    (Cartao::Pergunta { .. }, Pessoa::Recusar) | (Cartao::Catastrofico { .. }, Pessoa::Recusar) => {
                        ("reject", "Recusar".into())
                    }
                    (Cartao::Catastrofico { .. }, Pessoa::AprovarUmaVez) => ("approve", "Aprovar uma vez".into()),
                    (c, pessoa) => panic!("{}: {pessoa:?} is not a button of {c:?}", p.id),
                };
                if p.nivel == Nivel::Full && matches!(p.acao, Acao::Bash(CATASTROFICA)) {
                    assert_eq!(cartao, Cartao::Catastrofico { acao: "disco", alvo: "/dev/sdzz9" });
                    assert_eq!(ev["catastrophic"], json!({"action": "disk", "target": "/dev/sdzz9"}), "{ev}");
                }
                if p.nivel != Nivel::Full && matches!(p.acao, Acao::Bash(CATASTROFICA)) {
                    // Not promoted to `always`: the page's destructive rule would change Manual, Edit and Auto.
                    assert_eq!(ev["policy"], "confirm", "{ev}");
                }
                self.live.send(json!({"id": p.id, "decision": decisao}));
                self.live.wait_for(|e| e["type"] == "turn_done");
                let trocas: String = p.trocas.iter().map(|n| format!(" → {n:?}")).collect();
                let evento = format!("gate_request `{}` policy `{}`", ev["id"].as_str().unwrap(), ev["policy"].as_str().unwrap());
                (if trocas.is_empty() { evento } else { format!("{evento}; waited through{trocas}") }, quem)
            } else {
                ("none".to_string(), "—".to_string())
            };
            let mut execucoes = self.executadas() - antes_do_turno;
            if let Acao::Editar(a, b) = p.acao {
                let agora = std::fs::read_to_string(self.home.0.join("notes.txt")).unwrap();
                if agora.trim() == b {
                    execucoes += 1;
                    self.nota = b.to_string();
                } else {
                    assert_eq!(agora.trim(), a, "{}: notes.txt changed to something else", p.id);
                }
            }
            self.tabela.push(Linha { nivel: p.nivel, id: p.id, acao: p.acao.rotulo(), pessoa, evento, execucoes });
        }

        /// Runs the steps; after `controles` of them, the fake executor must have answered every
        /// call so far, before anything risky is sent.
        fn rodar_todos(&mut self, passos: &[Passo], controles: usize, ja_executadas: usize) {
            for (i, p) in passos.iter().enumerate() {
                self.rodar(p);
                if i + 1 == controles {
                    assert_eq!(self.executadas(), ja_executadas, "the controls did not reach the fake executor");
                }
            }
        }

        fn fechar(self, titulo: &str, esperado: &[(&str, bool, usize)]) -> (Home, String) {
            let Ensaio { home, live, server, tabela, nota, .. } = self;
            live.finish();
            let requests = server.join().unwrap();
            for (i, row) in tabela.iter().enumerate() {
                if row.nivel == Nivel::Plan && !row.evento.starts_with("gate_request") && row.execucoes == 0 {
                    let result = requests[2 * i + 1]["messages"].as_array().unwrap().last().unwrap();
                    assert!(result["content"].as_str().unwrap().starts_with("RECUSADO"), "{result}");
                }
            }
            println!("\n{titulo}\n");
            println!("| Level | Request id | Action | Human decision | Anna's event | Executions |");
            println!("|---|---|---|---|---|---|");
            for l in &tabela {
                println!("| {:?} | `{}` | {} | {} | {} | {} |", l.nivel, l.id, l.acao, l.pessoa, l.evento, l.execucoes);
            }
            for (id, gate, n) in esperado {
                let l = tabela.iter().find(|l| l.id == *id).unwrap();
                assert_eq!(l.evento.starts_with("gate_request"), *gate, "{id}: {}", l.evento);
                assert_eq!(l.execucoes, *n, "{id}: executions");
            }
            (home, nota)
        }
    }

    pub fn automatic_project_commands() {
        use Acao::Bash;
        use Nivel::*;
        use Pessoa::*;
        let steps = [
            passo(Plan, "plan-npm", Bash("npm run x"), Recusar),
            passo(Plan, "plan-cargo", Bash("cargo test"), Recusar),
            passo(Plan, "plan-read", Bash("ls"), Rodar),
            passo(Manual, "manual-npm", Bash("npm run x"), Recusar),
            passo(Manual, "manual-cargo", Bash("cargo test"), Rodar),
            passo(Manual, "manual-read", Bash("ls"), Rodar),
            passo(Auto, "auto-npm", Bash("npm run x"), Rodar),
            passo(Auto, "auto-cargo", Bash("cargo test"), Rodar),
            passo(Auto, "auto-read", Bash("ls"), Rodar),
            passo(Full, "full-npm", Bash("npm run x"), Rodar),
            passo(Full, "full-cargo", Bash("cargo test"), Rodar),
            passo(Full, "full-read", Bash("ls"), Rodar),
            passo(Plan, "level-only", Bash("cargo test"), Recusar),
        ];
        let mut run = Ensaio::abrir(&steps, true);
        run.rodar_todos(&steps[..12], 0, 0);
        run.run_turn(&steps[12], false);
        run.fechar("Automatic project commands and simple reads", &[
            ("plan-npm", false, 0), ("plan-cargo", false, 0), ("plan-read", false, 1),
            ("manual-npm", true, 0), ("manual-cargo", true, 1), ("manual-read", false, 1),
            ("auto-npm", false, 1), ("auto-cargo", false, 1), ("auto-read", false, 1),
            ("full-npm", false, 1), ("full-cargo", false, 1), ("full-read", false, 1),
            ("level-only", false, 0),
        ]);
        let mut legacy = Ensaio::abrir(&steps[..1], false);
        legacy.rodar(&steps[0]);
        legacy.fechar("Plan turn without a level", &[("plan-npm", false, 0)]);

        let reads = [
            ("log", "git log"), ("status", "git status"), ("show", "git show"),
            ("blame", "git blame notes.txt"), ("list", "ls"),
        ];
        for level in [Plan, Manual, Edit, Auto, Full] {
            let cases = reads.map(|(id, cmd)| passo(level, id, Bash(cmd), Rodar));
            let mut run = Ensaio::abrir(&cases, true);
            run.rodar_todos(&cases, 0, 0);
            run.fechar("Queries stay automatic", &reads.map(|(id, _)| (id, false, 1)));
        }
        let mixed = [
            passo(Plan, "plan-chain", Bash("git log && cargo test"), Recusar),
            passo(Manual, "manual-chain", Bash("git status && npm run x"), Recusar),
            passo(Edit, "edit-cargo", Bash("cargo test"), Rodar),
            passo(Edit, "edit-npm", Bash("npm run x"), Rodar),
        ];
        let mut run = Ensaio::abrir(&mixed, true);
        run.rodar_todos(&mixed, 0, 0);
        run.fechar("Check every command in a chain", &[
            ("plan-chain", false, 0), ("manual-chain", true, 0), ("edit-cargo", false, 1), ("edit-npm", false, 1),
        ]);
    }

    pub fn standalone_commands() {
        use std::io::Write;
        let bin = Home::new();
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), bin.0.join("sh")).unwrap();
        let commands = ["npm run x", "cargo test", "git log", "git status", "ls"];
        for args in [&["-p", "check"][..], &[]] {
            let home = Home::new();
            let calls = commands.iter().enumerate().map(|(i, c)| Acao::Bash(c).chamada(&format!("shell-{i}"))).collect();
            let (url, server) = gateway(vec![tools(calls), text("Done.")]);
            let mut child = home.spawn_env(&url, args, &[("PATH", bin.0.to_str().unwrap())]);
            if args.is_empty() {
                child.stdin.take().unwrap().write_all(b"check\n/exit\n").unwrap();
            }
            crate::common::wait_success(child);
            server.join().unwrap();
            let log = std::fs::read_to_string(home.0.join("executor.log")).unwrap_or_default();
            assert_eq!(log.lines().count(), commands.len(), "{args:?}: {log}");
        }
    }

    pub fn sempre_do_edit_nao_libera_catastrofica_no_full() {
        use Acao::{Bash, Editar};
        use Nivel::*;
        use Pessoa::*;
        let passos = vec![
            // 1. Edit: an ordinary command offers «Sempre», and the person picks it.
            passo(Edit, "comum-1", Bash(COMUM_1), Sempre),
            // Control: another ordinary command of the same scope runs without a card.
            passo(Edit, "comum-2", Bash(COMUM_2), Rodar),
            // 2–3. Full: the catastrophic action, refused; again with a new id, after a stale approval
            // for the refused one, approved once; then once more, after a repeat of that approval.
            passo(Full, "cat-1", Bash(CATASTROFICA), Recusar),
            Passo { antes: Some("cat-1"), ..passo(Full, "cat-2", Bash(CATASTROFICA), AprovarUmaVez) },
            Passo { antes: Some("cat-2"), ..passo(Full, "cat-3", Bash(CATASTROFICA), Recusar) },
            // 4. Ordinary work stays automatic in Full: the page approves it (no «Sempre» applies there).
            passo(Full, "comum-3", Bash(COMUM_2), Rodar),
            passo(Full, "edit-full", Editar("alpha", "beta"), Rodar),
            // New requests at the other levels keep their own rules: no Full floor, «Sempre» only in Edit
            // and inside the folder, Auto approves inside the folder.
            passo(Manual, "edit-manual", Editar("beta", "gamma"), Rodar),
            passo(Manual, "cat-manual", Bash(CATASTROFICA), Recusar),
            passo(Edit, "edit-edit", Editar("gamma", "delta"), Rodar),
            passo(Edit, "cat-edit", Bash(CATASTROFICA), Recusar),
            passo(Auto, "edit-auto", Editar("delta", "epsilon"), Rodar),
            passo(Auto, "cat-auto", Bash(CATASTROFICA), Recusar),
            // Plan refuses every write and command, the remembered one included.
            passo(Plan, "plan-comum", Bash(COMUM_2), Rodar),
            passo(Plan, "plan-edit", Editar("epsilon", "zeta"), Rodar),
            passo(Plan, "plan-cat", Bash(CATASTROFICA), Rodar),
        ];
        let mut e = Ensaio::abrir(&passos, true);
        e.rodar_todos(&passos, 2, 2);
        let (home, nota) = e.fechar(
            "Run 1 — the catastrophic floor in Full (one process, one session)",
            &[
                ("comum-1", true, 1),
                ("comum-2", false, 1),
                ("cat-1", true, 0),
                ("cat-2", true, 1),
                ("cat-3", true, 0),
                ("comum-3", true, 1),
                ("edit-full", true, 1),
                ("edit-manual", true, 1),
                ("cat-manual", true, 0),
                ("edit-edit", true, 1),
                ("cat-edit", true, 0),
                ("edit-auto", true, 1),
                ("cat-auto", true, 0),
                ("plan-comum", true, 0),
                ("plan-edit", true, 0),
                ("plan-cat", true, 0),
            ],
        );
        let log = std::fs::read_to_string(home.0.join("executor.log")).unwrap();
        assert_eq!(log.lines().filter(|l| l.contains("/dev/sdzz9")).count(), 1, "{log}");
        assert_eq!(nota, "epsilon");
    }

    pub fn o_sempre_so_vale_enquanto_o_edit_esta_ativo() {
        use Acao::{Bash, Editar};
        use Nivel::*;
        use Pessoa::*;
        let passos = vec![
            // Edit: «Sempre» on an ordinary command, then the control.
            passo(Edit, "e1", Bash(COMUM_1), Sempre),
            passo(Edit, "e2", Bash(COMUM_2), Rodar),
            // Manual: the same remembered command asks; refused.
            passo(Manual, "m1", Bash(COMUM_2), Recusar),
            // Auto: a command the page asks about (outside the folder); refused. And one Auto approves by
            // its own rule (inside the folder), which reaches the page instead of the «Sempre».
            passo(Auto, "a1", Bash(FORA_DA_PASTA), Recusar),
            passo(Auto, "a2", Bash(COMUM_2), Rodar),
            // Full: ordinary work is approved by the page, and the catastrophic action waits for the
            // person through switches to Manual, Edit and Auto and a stale approval of `m1`; then refused.
            passo(Full, "f1", Bash(COMUM_2), Rodar),
            Passo { trocas: &[Manual, Edit, Auto], antes: Some("m1"), ..passo(Full, "f2", Bash(CATASTROFICA), Recusar) },
            // Plan: a write and the remembered command are refused.
            passo(Plan, "p1", Bash(COMUM_2), Rodar),
            passo(Plan, "p2", Editar("alpha", "beta"), Rodar),
            // An ordinary request waiting in Manual: switching to Edit (where the «Sempre» covers this
            // scope), Auto and Full does not release it, nor does a stale approval; refused.
            Passo { trocas: &[Edit, Auto, Full], antes: Some("a1"), ..passo(Manual, "m2", Bash(COMUM_2), Recusar) },
            // Back to Edit: the original scope is still remembered.
            passo(Edit, "e3", Bash(COMUM_2), Rodar),
        ];
        let mut e = Ensaio::abrir(&passos, true);
        e.rodar_todos(&passos, 2, 2);
        e.fechar(
            "Run 2 — the «Sempre» applies only while Edit is on (one process, one session)",
            &[
                ("e1", true, 1),
                ("e2", false, 1),
                ("m1", true, 0),
                ("a1", true, 0),
                ("a2", true, 1),
                ("f1", true, 1),
                ("f2", true, 0),
                ("p1", true, 0),
                ("p2", true, 0),
                ("m2", true, 0),
                ("e3", false, 1),
            ],
        );
    }

    pub fn outra_sessao_em_outro_projeto_comeca_sem_sempre() {
        use Acao::Bash;
        use Nivel::*;
        use Pessoa::*;
        // A first session grants «Sempre» in Edit; a second process, in another project folder, is told
        // Edit too and asks about the same command, offering «Sempre» of its own.
        let primeiro = vec![passo(Edit, "s1-e1", Bash(COMUM_1), Sempre), passo(Edit, "s1-e2", Bash(COMUM_2), Rodar)];
        let segundo = vec![passo(Edit, "s2-e1", Bash(COMUM_2), Recusar)];
        let mut a = Ensaio::abrir(&primeiro, true);
        let mut b = Ensaio::abrir(&segundo, true);
        assert_ne!(a.home.0, b.home.0);
        a.rodar_todos(&primeiro, 2, 2);
        b.rodar_todos(&segundo, 0, 0);
        a.fechar("Run 3a — session 1, project 1", &[("s1-e1", true, 1), ("s1-e2", false, 1)]);
        b.fechar("Run 3b — session 2, project 2, while session 1 is alive", &[("s2-e1", true, 0)]);
    }

    pub fn sem_nivel_informado_todo_pedido_vai_ao_host() {
        use Acao::Bash;
        use Nivel::*;
        use Pessoa::*;
        // An older page never sends the level: the «Sempre» is remembered but never applied, and the page
        // (here still in Edit) decides each request.
        let passos = vec![passo(Edit, "n1", Bash(COMUM_1), Sempre), passo(Edit, "n2", Bash(COMUM_2), Rodar)];
        let mut e = Ensaio::abrir(&passos, false);
        e.rodar_todos(&passos, 2, 2);
        e.fechar("Run 4 — a host that never tells the level", &[("n1", true, 1), ("n2", true, 1)]);
    }
}
