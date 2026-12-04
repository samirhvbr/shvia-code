//! The host's approval level, and the one level where a remembered «Sempre» applies (0.17.0).
//!
//! The ShvIA Code page has five levels (Manual, Edit, Auto, Full, Plan) and decides every card
//! itself; until 0.16.9 the engine was never told which one was on. `anna` remembers the person's
//! «Sempre» (decision `always`) per tool name, and only Edit offers it. So a «Sempre» given in Edit
//! kept releasing later `confirm` requests after the page moved to Manual or Auto, without any
//! `gate_request`: measured on 04/12/2026, Manual ran `make lint` and Auto ran `make deploy` with no
//! card, although Manual asks before everything.
//!
//! Now the host tells the level with `{"type":"approval","level":"…"}`: at spawn, when it takes a
//! session back (a reload, a project coming back on screen) and on every change. The stdin reader
//! applies it at once and never queues it, like a `credential` line (see `interrupcao`), so a
//! request decided after the line was read already sees it. The remembered decisions apply only
//! while the level is `edit`; they are kept, so going back to Edit in the same process reuses them.
//! A process that was never told a level, or was told one it does not know, applies none and asks
//! the host: the host knows its level, the engine does not.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nivel {
    Manual,
    Edit,
    Auto,
    Full,
    Plan,
}

const NAO_INFORMADO: u8 = 0;
const DESCONHECIDO: u8 = 6;

static ATUAL: AtomicU8 = AtomicU8::new(NAO_INFORMADO);

fn codigo(n: Option<Nivel>) -> u8 {
    match n {
        Some(Nivel::Manual) => 1,
        Some(Nivel::Edit) => 2,
        Some(Nivel::Auto) => 3,
        Some(Nivel::Full) => 4,
        Some(Nivel::Plan) => 5,
        None => DESCONHECIDO,
    }
}

/// What a level line says: `Some(level)`, or `None` for a value this version does not know, which
/// counts as no level at all (nothing remembered applies).
pub fn definir(n: Option<Nivel>) {
    ATUAL.store(codigo(n), Ordering::SeqCst);
}

/// The level the host last told, if it told one this version knows.
pub fn atual() -> Option<Nivel> {
    match ATUAL.load(Ordering::SeqCst) {
        1 => Some(Nivel::Manual),
        2 => Some(Nivel::Edit),
        3 => Some(Nivel::Auto),
        4 => Some(Nivel::Full),
        5 => Some(Nivel::Plan),
        _ => None,
    }
}

/// May a remembered «Sempre» release a request now? Only under Edit, and only once the host said so.
pub fn sempre_vale() -> bool {
    atual() == Some(Nivel::Edit)
}

/// The level an `approval` line carries: `None` when the line is not one, `Some(None)` when it names
/// a level this version does not know.
pub fn da_linha(v: &serde_json::Value) -> Option<Option<Nivel>> {
    if v.get("type").and_then(|t| t.as_str()) != Some("approval") {
        return None;
    }
    Some(match v.get("level").and_then(|l| l.as_str()) {
        Some("manual") => Some(Nivel::Manual),
        Some("edit") => Some(Nivel::Edit),
        Some("auto") => Some(Nivel::Auto),
        Some("full") => Some(Nivel::Full),
        Some("plan") => Some(Nivel::Plan),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linha(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
    }

    // One test, because the state is process-wide: separate tests would race on it.
    #[test]
    fn only_a_told_edit_lets_a_remembered_always_apply() {
        assert_eq!(atual(), None, "a process starts without a level");
        assert!(!sempre_vale(), "untold: the host decides");
        for (texto, nivel) in [
            (r#"{"type":"approval","level":"manual"}"#, Some(Nivel::Manual)),
            (r#"{"type":"approval","level":"auto"}"#, Some(Nivel::Auto)),
            (r#"{"type":"approval","level":"full"}"#, Some(Nivel::Full)),
            (r#"{"type":"approval","level":"plan"}"#, Some(Nivel::Plan)),
            (r#"{"type":"approval","level":"yolo"}"#, None),
            (r#"{"type":"approval"}"#, None),
        ] {
            definir(da_linha(&linha(texto)).unwrap());
            assert_eq!(atual(), nivel, "{texto}");
            assert!(!sempre_vale(), "{texto}");
        }
        definir(da_linha(&linha(r#"{"type":"approval","level":"edit"}"#)).unwrap());
        assert!(sempre_vale());
        assert_eq!(da_linha(&linha(r#"{"type":"user","level":"edit"}"#)), None);
        definir(None);
        assert!(!sempre_vale(), "an unknown level after Edit turns the remembered decisions off");
    }
}
