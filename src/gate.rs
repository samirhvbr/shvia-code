//! Política de aprovação + o que mostrar antes de aprovar. A DECISÃO e o RENDER
//! do preview moram no `Frontend` (CLI = ANSI+stdin; JSON = evento+stdin),
//! porque quem mostra é quem pergunta. **Não existe modo yolo.**

use crate::catastrofe::{self, Catastrofe};
use crate::isolamento::Abrir;
use crate::menu::{self, Answer, Item};
use crate::term;
use std::io::{self, Write};

/// The engine's classification of one request. Not to be confused with the person's «Sempre»:
///
/// - `Policy::Always` is the ENGINE saying "ask every time" (destructive commands, instruction
///   files): no session approval covers it, and an NDJSON host's `always` decision is a refusal there.
/// - The person's «Sempre» (`t` in the terminal, decision `always` from an NDJSON host) is an ANSWER
///   to a `Confirm` request. The frontend remembers it per scope (tool name) for the rest of the
///   process and lets later `Confirm` requests of that scope through without asking, except an action
///   on the catastrophic short list ([`Preview::catastrofe`]) and, in an NDJSON Plan turn, any of them
///   (0.16.9). Those still go to whoever decides, with their policy unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Read-only, sem efeito colateral → roda sem perguntar.
    Auto,
    /// Mostra e pergunta [s]im/[n]ão/[t]udo-nesta-sessão.
    Confirm,
    /// Destrutivo: confirma SEMPRE; `t` não vale.
    Always,
}

impl Policy {
    pub fn as_str(self) -> &'static str {
        match self {
            Policy::Auto => "auto",
            Policy::Confirm => "confirm",
            Policy::Always => "always",
        }
    }
}

/// O que será aprovado, montado pela ferramenta e renderizado pelo frontend.
pub enum Preview<'a> {
    Diff { path: &'a str, old: &'a str, new: &'a str },
    /// `abrir`: what it asks for beyond the isolation (`isolamento`).
    Command { command: &'a str, why: &'a str, abrir: Option<&'a Abrir> },
    Commit { stat: &'a str, message: &'a str },
}

impl Preview<'_> {
    /// Is this request on the catastrophic short list (`catastrofe`)? Only a shell command can be:
    /// a file write is confined to the project by the guard.
    pub fn catastrofe(&self) -> Option<Catastrofe> {
        match self {
            Preview::Command { command, .. } => catastrofe::do_comando(command),
            _ => None,
        }
    }
}

/// Prompt de 1 caractere no stdin (usado pelo frontend CLI).
pub fn ask(msg: &str) -> char {
    print!("{msg}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_err() {
        return 'n';
    }
    line.trim().chars().next().unwrap_or('n')
}

/// A yes/no question. On a terminal it is the arrow-key menu with "Não" one key away; elsewhere
/// it is the old line on stdin. Anything but an explicit yes is a no.
pub fn confirm(question: &str) -> bool {
    let items = [Item { label: "Sim", hotkeys: "sy" }, Item { label: "Não", hotkeys: "n" }];
    match menu::choose(question, &items, 0) {
        Answer::Picked(0) => {
            println!("  {} Sim", term::green("✔"));
            true
        }
        Answer::Picked(_) | Answer::Cancelled => {
            println!("  {} Não", term::red("✘"));
            false
        }
        Answer::Unavailable => matches!(ask(&format!("  {question} [s]im / [n]ão > ")), 'S' | 's'),
    }
}
