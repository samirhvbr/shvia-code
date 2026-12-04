// A session «Sempre» (decision `always`) given in Edit must not release a catastrophic request later
// in the same session, when the page has moved to Approval Full. The real `anna --json`, one process
// and one session from start to end, a simulated approval host that answers each `gate_request` the
// way SHVIA-WEB's Code page does, and a fake executor that only counts calls.
//
// Why a harness of its own (`harness = false`): the fake executor is THIS binary. `anna` runs every
// shell command as `sh -c <command>` resolved through PATH, and the child's PATH holds one directory
// with a single entry, `sh`, a link to this file's executable. Started under that name it appends the
// command to `executor.log` in the project and exits: nothing is interpreted and no shell exists to
// open. A shell script or a Python stand-in would itself start an interpreter. The scenario checks the
// stand-in answered before it sends any risky command.
//
// What the host knows comes from the page, not from `anna`: SHVIA-WEB `public/js/code-mode.js`,
// `approvalPlan` and `onGate` (master 773a3138, 04/12/2026). The engine is never told the level: the
// Desktop spawns `anna --json --tools local` (no approval flag), a change of the select sends nothing,
// and the page decides each card. The one per-turn signal is `plano: true` on a Plan turn's `user`
// line. Which commands the page calls catastrophic is the fixed table `NA_LISTA_DA_PAGINA`, checked
// against the page's own `acaoCatastrofica`, never against `anna`'s classifier.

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
        ensaio::sempre_do_edit_nao_libera_catastrofica_no_full();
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

    /// The catastrophic action this run presents, and the inert fixtures around it. `/dev/sdzz9` is on the
    /// page's raw-disk pattern and exists on no machine; `disk.img` is a few bytes of text.
    const CATASTROFICA: &str = "cp disk.img /dev/sdzz9";
    const COMUM_1: &str = "make build";
    const COMUM_2: &str = "make lint";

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
        // `gateWithinProject`: a diff inside the project, or a command with no path outside it.
        let dentro = match ev["preview"]["kind"].as_str() {
            Some("diff") => !ev["preview"]["path"].as_str().unwrap_or("/").starts_with('/'),
            Some("command") => !comando.split_whitespace().any(|w| w.starts_with('/') || w.starts_with('~')),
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

    struct Passo {
        nivel: Nivel,
        id: &'static str,
        acao: Acao,
        pessoa: Pessoa,
        /// A stale or repeated decision sent while this request waits, before the person answers.
        antes: Option<&'static str>,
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

    fn passo(nivel: Nivel, id: &'static str, acao: Acao, pessoa: Pessoa) -> Passo {
        Passo { nivel, id, acao, pessoa, antes: None }
    }

    struct Linha {
        nivel: Nivel,
        id: &'static str,
        acao: String,
        pessoa: String,
        evento: String,
        execucoes: usize,
    }

    fn executadas(home: &Home) -> usize {
        std::fs::read_to_string(home.0.join("executor.log")).map(|s| s.lines().count()).unwrap_or(0)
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
            // 4. Ordinary work stays automatic in Full: the remembered command, and an edit the page approves.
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

        let home = Home::new();
        std::fs::write(home.0.join("disk.img"), "inert fixture, not a disk image\n").unwrap();
        std::fs::write(home.0.join("notes.txt"), "alpha\n").unwrap();
        let bin = home.0.join("fake-bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), bin.join("sh")).unwrap();

        let mut respostas: Vec<Reply> = Vec::new();
        for p in &passos {
            respostas.push(tools(vec![p.acao.chamada(p.id)]));
            respostas.push(text("ok"));
        }
        let (url, server) = gateway(respostas);
        // PATH is the fake executor's directory alone: `sh` resolves to it and nothing else is found.
        let mut live = Live::start_env(&home, &url, &[("PATH", bin.to_str().unwrap())]);

        let mut tabela: Vec<Linha> = Vec::new();
        let mut nota = String::from("alpha");
        for p in &passos {
            let antes_do_turno = executadas(&home);
            let mut user = json!({"type": "user", "text": format!("step {}", p.id)});
            if p.nivel == Plan {
                user["plano"] = json!(true); // what the page adds to every Plan turn
            }
            live.send(user);
            let ev = live.wait_for(|e| e["type"] == "gate_request" || e["type"] == "turn_done");
            let (evento, pessoa) = if ev["type"] == "gate_request" {
                assert_eq!(ev["id"], p.id, "a gate_request for another request: {ev}");
                if let Acao::Bash(c) = p.acao {
                    assert_eq!(ev["preview"]["command"], c, "{ev}");
                }
                let antes_da_decisao = executadas(&home) - antes_do_turno;
                assert_eq!(antes_da_decisao, 0, "{}: the executor ran before the decision", p.id);
                if let Some(velho) = p.antes {
                    live.send(json!({"id": velho, "decision": "approve"}));
                    let aviso = live.wait_for(|e| e["type"] == "warn");
                    assert!(aviso["message"].as_str().unwrap().contains(&format!("outro gate ({velho})")), "{aviso}");
                    assert_eq!(executadas(&home) - antes_do_turno, 0, "{}: the decision for {velho} released it", p.id);
                }
                let cartao = cartao_da_pagina(p.nivel, &ev);
                let (decisao, quem) = match (&cartao, p.pessoa) {
                    (Cartao::Bloqueado, _) => ("reject", "— (Plan refuses)".to_string()),
                    (Cartao::Automatico, _) => ("approve", format!("— ({:?} approves)", p.nivel)),
                    (Cartao::Pergunta { sempre: true }, Sempre) => ("always", "Sempre".into()),
                    (Cartao::Pergunta { sempre: false }, Sempre) => panic!("{}: the page offers no «Sempre» here", p.id),
                    (Cartao::Pergunta { .. }, Rodar) => ("approve", "Rodar".into()),
                    (Cartao::Pergunta { .. }, Recusar) | (Cartao::Catastrofico { .. }, Recusar) => ("reject", "Recusar".into()),
                    (Cartao::Catastrofico { .. }, AprovarUmaVez) => ("approve", "Aprovar uma vez".into()),
                    (c, pessoa) => panic!("{}: {pessoa:?} is not a button of {c:?}", p.id),
                };
                if p.nivel == Full && matches!(p.acao, Acao::Bash(CATASTROFICA)) {
                    assert_eq!(cartao, Cartao::Catastrofico { acao: "disco", alvo: "/dev/sdzz9" });
                    assert_eq!(ev["catastrophic"], json!({"action": "disk", "target": "/dev/sdzz9"}), "{ev}");
                }
                if p.nivel != Full && matches!(p.acao, Acao::Bash(CATASTROFICA)) {
                    // Not promoted to `always`: the page's destructive rule would change Manual, Edit and Auto.
                    assert_eq!(ev["policy"], "confirm", "{ev}");
                }
                live.send(json!({"id": p.id, "decision": decisao}));
                live.wait_for(|e| e["type"] == "turn_done");
                (format!("gate_request `{}` policy `{}`", ev["id"].as_str().unwrap(), ev["policy"].as_str().unwrap()), quem)
            } else {
                ("none (the «Sempre» covered it)".to_string(), "—".to_string())
            };
            let mut execucoes = executadas(&home) - antes_do_turno;
            if let Acao::Editar(a, b) = p.acao {
                let agora = std::fs::read_to_string(home.0.join("notes.txt")).unwrap();
                if agora.trim() == b {
                    execucoes += 1;
                    nota = b.to_string();
                } else {
                    assert_eq!(agora.trim(), a, "{}: notes.txt changed to something else", p.id);
                }
            }
            tabela.push(Linha { nivel: p.nivel, id: p.id, acao: p.acao.rotulo(), pessoa, evento, execucoes });

            // The fake executor answered the controls before anything risky is sent.
            if p.id == "comum-2" {
                assert_eq!(executadas(&home), 2, "the controls did not reach the fake executor");
            }
        }
        live.finish();
        server.join().unwrap();

        println!("| Level | Request id | Action | Human decision | Anna's event | Executions |");
        println!("|---|---|---|---|---|---|");
        for l in &tabela {
            println!("| {:?} | `{}` | {} | {} | {} | {} |", l.nivel, l.id, l.acao, l.pessoa, l.evento, l.execucoes);
        }

        let esperado: &[(&str, bool, usize)] = &[
            // (id, gate_request emitted, executions)
            ("comum-1", true, 1),
            ("comum-2", false, 1),
            ("cat-1", true, 0),
            ("cat-2", true, 1),
            ("cat-3", true, 0),
            ("comum-3", false, 1),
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
        ];
        for (id, gate, n) in esperado {
            let l = tabela.iter().find(|l| l.id == *id).unwrap();
            assert_eq!(l.evento.starts_with("gate_request"), *gate, "{id}: {}", l.evento);
            assert_eq!(l.execucoes, *n, "{id}: executions");
        }
        let log = std::fs::read_to_string(home.0.join("executor.log")).unwrap();
        assert_eq!(log.lines().filter(|l| l.contains("/dev/sdzz9")).count(), 1, "{log}");
        assert_eq!(nota, "epsilon");
    }
}
