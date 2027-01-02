//! `JsonSink` — o `Frontend` que fala **NDJSON** (uma linha JSON por evento) em
//! vez de ANSI. É o que permite embutir o motor do `anna` numa casca externa
//! (aba Agente do SShvTerm, extensão de editor, CI): o host lê os eventos do
//! stdout e responde as aprovações escrevendo `{"decision":...}` no stdin.
//! Contrato completo: docs/embedding.md.

use crate::diff;
use crate::frontend::Frontend;
use crate::gate::{Policy, Preview};
use crate::interrupcao;
use crate::isolamento::Abrir;
use crate::nivel;
use crate::telemetry::Telemetry;
use crate::types::{Event, ToolCall};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{self, Write};

#[derive(Default)]
pub struct JsonSink {
    /// Escopos liberados por "sempre nesta sessão" (decision=always).
    allowed: HashSet<String>,
    approved_now: bool,
    /// The turn in progress came with `plano: true` (the page's Plan level): no session «Sempre»
    /// applies to it, so every write and command reaches the host, which refuses it.
    plano: bool,
    /// `--json -p`: o processo termina após um turno, sem sessão para retomar —
    /// muda o conselho do `aviso_teto` (não existe "continua" possível).
    single_shot: bool,
}

impl JsonSink {
    pub fn new(single_shot: bool) -> Self {
        Self { single_shot, ..Self::default() }
    }

    /// Marks the next turn as a Plan turn (`{"type":"user","plano":true}`) or not.
    pub fn turno_de_plano(&mut self, plano: bool) {
        self.plano = plano;
    }

    fn emit(&self, v: Value) {
        if let Ok(s) = serde_json::to_string(&v) {
            let stdout = io::stdout();
            let mut lock = stdout.lock();
            let _ = writeln!(lock, "{s}");
            let _ = lock.flush();
        }
    }
}

fn preview_json(p: &Preview) -> Value {
    match p {
        Preview::Diff { path, old, new } => {
            json!({"kind":"diff","path":path,"diff":diff::unified(path, old, new, false)})
        }
        Preview::Command { command, why, abrir: None } => json!({"kind":"command","command":command,"why":why}),
        // The reason also says it in words, for a host that does not know the fields yet.
        Preview::Command { command, why, abrir: Some(a) } => {
            let mut v = json!({"kind":"command","command":command,"why":format!("[{}] {why}", a.em_palavras())});
            match a {
                Abrir::Tudo | Abrir::Servico => v["outside_sandbox"] = json!(true),
                Abrir::Rede => v["sandbox_network"] = json!(true),
                Abrir::Portas(nomes) => v["sandbox_ports"] = json!(nomes),
            }
            v
        }
        Preview::Commit { stat, message } => json!({"kind":"commit","stat":stat,"message":message}),
    }
}

impl Frontend for JsonSink {
    fn command_level(&self) -> Option<nivel::Nivel> {
        if self.plano { Some(nivel::Nivel::Plan) } else { nivel::atual() }
    }

    fn on_event(&mut self, ev: &Event) {
        match ev {
            Event::Model { model, server_label, .. } => {
                self.emit(json!({"type":"model","model":model,"server":server_label}))
            }
            Event::TextDelta(d) => self.emit(json!({"type":"text","delta":d})),
            Event::ToolCall(c) => {
                self.emit(json!({"type":"tool_call","id":c.id,"name":c.name,"arguments":c.arguments}))
            }
            _ => {}
        }
    }

    fn end_stream(&mut self) {}

    fn tool_result(&mut self, call: &ToolCall, out: &str) {
        self.emit(json!({"type":"tool_result","id":call.id,"name":call.name,"bytes":out.len(),"content":out}));
    }

    fn turn_end(&mut self, tel: &Telemetry) {
        self.emit(json!({"type":"usage","tokens":tel.tokens,"cost":tel.cost,"estimated":tel.estimated}));
        self.emit(json!({"type":"turn_done"}));
    }

    fn error(&mut self, msg: &str) {
        self.emit(json!({"type":"error","message":msg}));
    }

    fn warn(&mut self, msg: &str) {
        self.emit(json!({"type":"warn","message":msg}));
    }

    fn pedir_credencial(&mut self) -> bool {
        // No key in the event: the host already has it, and the event is read by a page.
        self.emit(json!({"type":"credential_expired"}));
        true
    }

    fn turno_interrompido(&mut self) {
        // A machine-readable marker before `usage`/`turn_done`, so a host can tell a stopped
        // turn from a finished one without parsing the warning text.
        self.emit(json!({"type":"interrupted"}));
    }

    fn continuar_apos_teto(&mut self, _teto: usize) -> bool {
        // Nunca pergunta. Bloquear esperando uma resposta que hosts existentes
        // não conhecem seria deadlock; e rotear pelo `gate_request` deixaria o
        // modo Auto do host aprovar sozinho — loop sem humano, exatamente o que
        // o teto (A6) existe para impedir. O `aviso_teto` orienta a retomada.
        false
    }

    fn aviso_teto(&mut self, teto: usize) {
        let dica = if self.single_shot {
            "o processo termina sem persistir sessão: rode de novo com um teto maior \
             (env SHVIA_MAX_VOLTAS ou `max_voltas` no config.toml)"
        } else {
            // Sessão persistente: `messages` vive no loop do main, então o
            // próximo turno retoma de onde parou. A CASCA mostra este texto na
            // timeline do usuário — o payload NDJSON (`{"type":"user",
            // "text":"continua"}`, docs/embedding.md) é assunto de quem
            // implementa o host, não de quem lê a tela: em 19/08 esta string
            // apareceu como JSON cru para o usuário no app desktop.
            "a sessão continua viva: peça \"continua\" para retomar de onde parou, \
             ou aumente o teto (`max_voltas` no config.toml)"
        };
        self.warn(&format!("teto de {teto} voltas do turno atingido — {dica}."));
    }

    fn approved_now(&self) -> bool {
        self.approved_now
    }

    fn approve(&mut self, policy: Policy, scope: &str, id: &str, preview: &Preview) -> bool {
        self.approved_now = false;
        if policy == Policy::Auto {
            return true;
        }
        // The person's «Sempre» covers a later `confirm` request of the scope only while the host's
        // level is Edit, the one level that offers it (0.17.0, `nivel`): after Manual, Auto, Full or
        // Plan is told, or before any level is, the request goes to the host, which decides it by its
        // own level. The decision stays remembered, so back in Edit it applies again. Even in Edit two
        // kinds go to the host with their policy unchanged (0.16.9): an action on the catastrophic
        // short list, and any request of a Plan turn (`plano: true`).
        let catastrofe = preview.catastrofe();
        if policy == Policy::Confirm
            && nivel::sempre_vale()
            && self.allowed.contains(scope)
            && catastrofe.is_none()
            && !self.plano
        {
            return true;
        }
        let mut pedido = json!({
            "type": "gate_request",
            "id": id,
            "scope": scope,
            "policy": policy.as_str(),
            "preview": preview_json(preview),
        });
        if let Some(c) = &catastrofe {
            pedido["catastrophic"] = c.json();
        }
        self.emit(pedido);
        // Bloqueia até chegar a decisão do host no stdin:
        //   {"decision":"approve"|"always"|"reject"}
        // Robustez: linhas em branco ou sem "decision" (ex.: um {"type":"user"} que
        // chegou fora de hora) são IGNORADAS em vez de virarem um reject silencioso;
        // um {"type":"exit"} durante o gate cancela (nega, seguro); EOF → nega.
        // A `cancel` while the gate waits stops the turn: the action is refused (0.14.0).
        loop {
            let line = match interrupcao::linha_do_host_no_turno() {
                interrupcao::Linha::Texto(l) => l,
                interrupcao::Linha::Fim | interrupcao::Linha::Interrompido => return false,
            };
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(t).unwrap_or(Value::Null);
            if let Some(decision) = v.get("decision").and_then(|d| d.as_str()) {
                // A decision names its gate (0.15.8). One for another gate — a late answer to a gate
                // that a cancel or an exit already closed, still queued — must not decide this one:
                // it would approve a command the person never saw. Until 0.15.8 the next decision
                // was taken whatever its id. A host that sends no id keeps the old behavior.
                if let Some(outro) = v.get("id").and_then(|x| x.as_str()) {
                    if !id.is_empty() && outro != id {
                        self.warn(&format!("decisão para outro gate ({outro}) ignorada; este espera {id}"));
                        continue;
                    }
                }
                // Hosts in Auto can answer ordinary requests without showing a card.
                self.approved_now = policy == Policy::Always || self.command_level() != Some(nivel::Nivel::Auto);
                return match decision {
                    "approve" => true,
                    "always" if policy == Policy::Confirm => {
                        self.allowed.insert(scope.to_string());
                        true
                    }
                    _ => false,
                };
            }
            if v.get("type").and_then(|x| x.as_str()) == Some("exit") {
                return false; // cancela o gate; o motor encerra logo em seguida
            }
            // qualquer outra linha durante um gate pendente: ignora e segue esperando
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_nunca_ganha_lote_extra() {
        // Regra A6 (§2.7): no NDJSON a pergunta de continuação NÃO existe — nem
        // pelo gate_request (o modo Auto do host aprovaria sozinho, loop sem
        // humano). Vale para o host persistente e para o --json -p.
        assert!(!JsonSink::new(false).continuar_apos_teto(100));
        assert!(!JsonSink::new(true).continuar_apos_teto(100));
    }
}
