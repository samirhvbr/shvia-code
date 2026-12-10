//! The short list of catastrophic shell actions, ported from the ShvIA Web Code page
//! (SHVIA-WEB `public/js/code-mode.js`, `acaoCatastrofica`, master 773a3138 of 04/12/2026).
//!
//! **Why `anna` needs the page's list (0.16.9).** The page decides every card, and in Approval Full
//! it approves ordinary work by itself but asks the person, on that request's own card, before any
//! action on this list. That only works if the request reaches the page. A session «Sempre»
//! (decision `always`, given on a card in Edit) is remembered HERE, per scope, and until 0.16.9 it
//! released every later `confirm` request of the scope without a `gate_request`: after one «Sempre»
//! on `make build`, `cp disk.img /dev/sdb` ran in Full with no card. The engine is never told the
//! level (the Desktop spawns `anna --json --tools local`, and switching to Full sends nothing), so
//! it cannot know Full from Edit; what it can do is never let the session «Sempre» cover an action
//! on this list, and ask the host, which knows the level.
//!
//! **It does not change the request's policy.** The request stays `confirm` (or `always`, when
//! [`crate::tools::shell_policy`] already said so). Promoting it to [`crate::gate::Policy::Always`]
//! would make the page treat it as destructive at every level, and the owner decided (03–04/12/2026)
//! that the floor is Full's alone: Manual, Edit and Auto keep their own rules for it.
//!
//! What it reads is the command TEXT: a tripwire, not a sandbox. A target built at run time
//! (`xargs rm -rf`, a variable other than HOME) is not seen, as on the page. The patterns were
//! adapted by the page from the "hardline" floor of Hermes Agent (NousResearch/hermes-agent,
//! `tools/approval_detection.py`; MIT License, Copyright (c) 2025 Nous Research). A change to the
//! page's list is a change here: the two are kept equal by hand, and
//! `the_pages_fixtures_classify_the_same` holds the cases the page's own tests use.

use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

/// What a request would do, if it is on the list: the kind and the target the card names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catastrofe {
    /// `root`, `home`, `system`, `app`, `format`, `disk` or `fork_bomb`.
    pub acao: &'static str,
    /// The path or device, when there is one (a fork bomb has none).
    pub alvo: Option<String>,
}

impl Catastrofe {
    fn de(acao: &'static str, alvo: &str) -> Option<Self> {
        Some(Self { acao, alvo: Some(alvo.to_string()) })
    }

    /// The `catastrophic` field of a `gate_request` (docs/embedding.md).
    pub fn json(&self) -> Value {
        json!({"action": self.acao, "target": self.alvo})
    }
}

/// The short list's verdict on a shell command line.
pub fn do_comando(linha: &str) -> Option<Catastrofe> {
    da_linha(linha, 0)
}

fn re(cell: &'static OnceLock<Regex>, padrao: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(padrao).expect("static pattern"))
}

fn disco_cru(a: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^/dev/(?:(?:sd|hd|vd|xvd)[a-z]+\d*|nvme\d+(?:n\d+)?(?:p\d+)?|mmcblk\d+(?:p\d+)?|r?disk\d+(?:s\d+)?)$").is_match(a)
}

const PASTAS_DO_SISTEMA: &[&str] = &[
    "/home", "/users", "/root", "/etc", "/usr", "/var", "/bin", "/sbin", "/boot", "/lib", "/lib32", "/lib64", "/opt",
    "/srv", "/mnt", "/media", "/volumes", "/system", "/library", "/applications", "/private", "/dev", "/proc", "/sys",
];

/// Where the app and its runners live (SHVIA-DESKTOP: productName ShvIA, identifier cloud.blue3.shvia).
fn do_app(a: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &R,
        r"^~?/?(?:.*/)?applications/shvia\.app$|(?:^|/)cloud\.blue3\.shvia$|(?:^|/)shvia-(?:claude|codex)-runner$|^/usr/(?:bin|lib)/(?:shv-ia|shvia-desktop|shvia)$|/application support/shvia$|/appdata/local/shvia$",
    );
    r.is_match(&alvo_limpo(a).to_lowercase())
}

/// Wrappers: behind one, the command is the first word this list judges.
const EMBRULHOS: &[&str] = &[
    "sudo", "doas", "env", "exec", "nohup", "setsid", "time", "nice", "ionice", "command", "builtin", "timeout", "stdbuf",
    "chrt", "taskset", "xargs", "caffeinate", "unbuffer", "flock", "{", "!", "then", "do", "else",
];
const SHELLS_COM_C: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "ash"];
const DO_PISO: &[&str] = &[
    "rm", "rmdir", "unlink", "dd", "cp", "mv", "install", "tee", "shred", "blkdiscard", "wipefs", "mke2fs", "diskutil",
    "find", "eval", "su", "runuser", "watch",
];

fn do_piso(base: &str) -> bool {
    DO_PISO.contains(&base) || SHELLS_COM_C.contains(&base) || base.starts_with("mkfs") || base.starts_with("newfs")
}

fn base_de(w: &str) -> String {
    w.rsplit('/').next().unwrap_or(w).to_lowercase()
}

/// The simple commands of a line, as word lists with the quotes resolved: `rm -rf "$HOME"` →
/// [rm, -rf, $HOME]. A command ends at ; & | ( ) a newline or a backtick, and `$(` starts one. A
/// substitution INSIDE double quotes (`echo "$(rm -rf ~)"`) runs too: its text goes to `dentro`.
fn comandos_da_linha(c: &str, dentro: &mut Vec<String>) -> Vec<Vec<String>> {
    let ch: Vec<char> = c.chars().collect();
    let mut cmds = Vec::new();
    let mut atual: Vec<String> = Vec::new();
    let mut palavra: Option<String> = None;
    let mut q: Option<char> = None;
    fn fecha_palavra(atual: &mut Vec<String>, palavra: &mut Option<String>) {
        if let Some(p) = palavra.take() {
            atual.push(p);
        }
    }
    fn fecha_comando(cmds: &mut Vec<Vec<String>>, atual: &mut Vec<String>, palavra: &mut Option<String>) {
        fecha_palavra(atual, palavra);
        if !atual.is_empty() {
            cmds.push(std::mem::take(atual));
        }
    }
    let mut i = 0;
    while i < ch.len() {
        let c0 = ch[i];
        if q == Some('\'') {
            if c0 == '\'' {
                q = None;
            } else {
                palavra.get_or_insert_with(String::new).push(c0);
            }
            i += 1;
            continue;
        }
        if q == Some('"') {
            if c0 == '"' {
                q = None;
                i += 1;
                continue;
            }
            if c0 == '\\' && i + 1 < ch.len() {
                palavra.get_or_insert_with(String::new).push(ch[i + 1]);
                i += 2;
                continue;
            }
            if c0 == '`' || (c0 == '$' && ch.get(i + 1) == Some(&'(')) {
                let fim = if c0 == '`' { ch[i + 1..].iter().position(|&x| x == '`').map(|p| p + i + 1) } else { fim_do_parentese(&ch, i + 1) };
                if let Some(f) = fim {
                    let ini = if c0 == '`' { i + 1 } else { i + 2 };
                    dentro.push(ch[ini..f].iter().collect());
                }
            }
            palavra.get_or_insert_with(String::new).push(c0);
            i += 1;
            continue;
        }
        if c0 == '\'' || c0 == '"' {
            q = Some(c0);
            palavra.get_or_insert_with(String::new);
            i += 1;
            continue;
        }
        if c0 == '\\' && i + 1 < ch.len() {
            palavra.get_or_insert_with(String::new).push(ch[i + 1]);
            i += 2;
            continue;
        }
        if c0 == '$' && ch.get(i + 1) == Some(&'{') {
            if let Some(f) = ch[i..].iter().position(|&x| x == '}').map(|p| p + i) {
                palavra.get_or_insert_with(String::new).extend(&ch[i..=f]);
                i = f + 1;
                continue;
            }
        }
        if c0 == '$' && ch.get(i + 1) == Some(&'(') {
            fecha_comando(&mut cmds, &mut atual, &mut palavra);
            i += 2;
            continue;
        }
        if matches!(c0, ';' | '&' | '|' | '(' | ')' | '\n' | '`') {
            fecha_comando(&mut cmds, &mut atual, &mut palavra);
            i += 1;
            continue;
        }
        if c0.is_whitespace() {
            fecha_palavra(&mut atual, &mut palavra);
            i += 1;
            continue;
        }
        palavra.get_or_insert_with(String::new).push(c0);
        i += 1;
    }
    fecha_comando(&mut cmds, &mut atual, &mut palavra);
    cmds
}

/// The `)` that closes the `(` at `abre`.
fn fim_do_parentese(ch: &[char], abre: usize) -> Option<usize> {
    let mut prof = 1;
    for (i, &c) in ch.iter().enumerate().skip(abre + 1) {
        if c == '(' {
            prof += 1;
        } else if c == ')' {
            prof -= 1;
            if prof == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// The command a word list really runs: past `VAR=value`, and past a wrapper (sudo, nice, timeout…).
fn sem_embrulho(ws: &[String]) -> &[String] {
    static ATRIB: OnceLock<Regex> = OnceLock::new();
    let atrib = re(&ATRIB, r"^[A-Za-z_]\w*=");
    let mut i = 0;
    while i < ws.len() && atrib.is_match(&ws[i]) {
        i += 1;
    }
    if i < ws.len() && EMBRULHOS.contains(&base_de(&ws[i]).as_str()) {
        return match (i + 1..ws.len()).find(|&j| do_piso(&base_de(&ws[j]))) {
            Some(j) => &ws[j..],
            None => &[],
        };
    }
    &ws[i..]
}

/// Collapse a target to compare it: `//` → `/`, and drop a trailing `/`, `/*`, `/.*` or `/.`.
fn alvo_limpo(a: &str) -> String {
    static BARRAS: OnceLock<Regex> = OnceLock::new();
    static FIM: OnceLock<Regex> = OnceLock::new();
    let mut s = re(&BARRAS, r"/{2,}").replace_all(&a.replace('\\', "/"), "/").into_owned();
    loop {
        let novo = re(&FIM, r"/(?:\.?\*|\.)?$").replace(&s, "").into_owned();
        if novo == s || novo.is_empty() {
            return novo;
        }
        s = novo;
    }
}

fn e_raiz(a: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    static BARRAS: OnceLock<Regex> = OnceLock::new();
    a.starts_with('/')
        && (re(&R, r"^/(?:\.{1,2}/?)*\*?$").is_match(&re(&BARRAS, r"/{2,}").replace_all(a, "/")) || alvo_limpo(a).is_empty())
}

fn e_casa(a: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^~[\w.-]*$|^\$(?:HOME|\{HOME\})$|(?i:^/(?:home|Users)/[^/]+$)|^/(?:var/)?root$").is_match(&alvo_limpo(a))
}

fn pasta_do_sistema(a: &str) -> bool {
    PASTAS_DO_SISTEMA.contains(&alvo_limpo(a).to_lowercase().as_str())
}

/// `find <starting points> … -delete` (or `-exec rm …`): the starting points are what it walks.
fn do_find(args: &[String]) -> Option<Catastrofe> {
    static OPC: OnceLock<Regex> = OnceLock::new();
    static RM: OnceLock<Regex> = OnceLock::new();
    let mut k = 0;
    while k < args.len() && re(&OPC, r"^-(?:[HLP]|O\d*|D)$").is_match(&args[k]) {
        k += if args[k] == "-D" { 2 } else { 1 };
    }
    let mut inicio = Vec::new();
    while k < args.len() && !args[k].starts_with(['-', '(', '!']) {
        inicio.push(&args[k]);
        k += 1;
    }
    let expr = args.get(k..).unwrap_or(&[]);
    let apaga = expr.iter().any(|e| e == "-delete")
        || expr.iter().enumerate().any(|(e, x)| {
            matches!(x.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")
                && re(&RM, r"^(?:rm|rmdir|unlink|shred)$").is_match(&base_de(expr.get(e + 1).map_or("", |s| s.as_str())))
        });
    if !apaga {
        return None;
    }
    for a in inicio {
        if e_raiz(a) {
            return Catastrofe::de("root", a);
        }
        if e_casa(a) {
            return Catastrofe::de("home", a);
        }
        if pasta_do_sistema(a) {
            return Catastrofe::de("system", a);
        }
        if do_app(a) {
            return Catastrofe::de("app", a);
        }
    }
    None
}

fn do_comando_simples(ws: &[String], prof: u8) -> Option<Catastrofe> {
    let w = sem_embrulho(ws);
    let (primeiro, args) = w.split_first()?;
    let cmd = base_de(primeiro);
    // What runs a script: `bash -c "…"`, `eval "…"`, `su -c "…"`, `runuser -c "…"`, `watch '…'`.
    if cmd == "watch" && prof < 4 {
        return args.iter().filter(|a| !a.starts_with('-')).find_map(|a| da_linha(a, prof + 1));
    }
    if (SHELLS_COM_C.contains(&cmd.as_str()) || cmd == "eval" || cmd == "su" || cmd == "runuser") && prof < 4 {
        static OPC_C: OnceLock<Regex> = OnceLock::new();
        let script = if cmd == "eval" {
            Some(args.join(" "))
        } else {
            args.iter()
                .position(|a| (re(&OPC_C, r"(?i)^-[a-z]*c[a-z]*$").is_match(a) && !a.starts_with("--")) || a == "--command")
                .map(|k| args.get(k + 1).cloned().unwrap_or_default())
        };
        if let Some(s) = script.filter(|s| !s.is_empty()) {
            return da_linha(&s, prof + 1);
        }
    }
    if cmd == "find" {
        return do_find(args);
    }
    if matches!(cmd.as_str(), "rm" | "rmdir" | "unlink") {
        let mut recursivo = cmd == "rmdir";
        let mut alvos = Vec::new();
        let mut fim_das_opcoes = false;
        for a in args {
            if !fim_das_opcoes && a == "--" {
                fim_das_opcoes = true;
            } else if !fim_das_opcoes && a.starts_with("--") {
                recursivo |= a == "--recursive" || a == "--dir";
            } else if !fim_das_opcoes && a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| c.is_ascii_alphabetic()) {
                recursivo |= a.contains(['r', 'R']);
            } else {
                alvos.push(a);
            }
        }
        for a in alvos {
            if recursivo && e_raiz(a) {
                return Catastrofe::de("root", a);
            }
            if recursivo && e_casa(a) {
                return Catastrofe::de("home", a);
            }
            if recursivo && pasta_do_sistema(a) {
                return Catastrofe::de("system", a);
            }
            if do_app(a) {
                return Catastrofe::de("app", a);
            }
        }
        return None;
    }
    static APAGA_DISCO: OnceLock<Regex> = OnceLock::new();
    if cmd.starts_with("mkfs")
        || cmd.starts_with("newfs")
        || cmd == "mke2fs"
        || cmd == "wipefs"
        || (cmd == "diskutil"
            && args.iter().any(|a| re(&APAGA_DISCO, r"(?i)^(?:erase|zero|random|secureerase|reformat|partitiondisk)").is_match(a)))
    {
        let alvo = args.iter().rfind(|a| !a.starts_with('-')).cloned().unwrap_or(cmd.clone());
        return Some(Catastrofe { acao: "format", alvo: Some(alvo) });
    }
    if cmd == "dd" {
        return args
            .iter()
            .find_map(|a| a.strip_prefix("of=").filter(|d| disco_cru(d)))
            .and_then(|d| Catastrofe::de("disk", d));
    }
    if matches!(cmd.as_str(), "tee" | "shred" | "blkdiscard") {
        return args.iter().find(|a| disco_cru(a.strip_prefix("of=").unwrap_or(a))).and_then(|d| Catastrofe::de("disk", d));
    }
    if matches!(cmd.as_str(), "cp" | "mv" | "install") {
        return args.last().filter(|a| disco_cru(a)).and_then(|d| Catastrofe::de("disk", d));
    }
    None
}

/// A fork bomb: a function that calls itself twice in the background, any spacing, any name.
/// The page's pattern uses a back-reference; here the four names are compared after the match.
fn fork_bomb(c: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &R,
        r"(?:^|[^\w])([A-Za-z_:][\w:]*)\s*\(\s*\)\s*\{\s*([A-Za-z_:][\w:]*)\s*\|\s*([A-Za-z_:][\w:]*)\s*&\s*\}\s*;?\s*([A-Za-z_:][\w:]*)",
    );
    // Every start position is tried, not only non-overlapping matches: a decoy such as `x(){ y|z& };` matches with
    // unequal names and would otherwise swallow the next function's name as its 4th group, hiding the real bomb
    // after it. The page's back-reference backtracks into it; this loop does the same by moving one character on.
    let mut inicio = 0;
    while let Some(m) = r.captures_at(c, inicio) {
        if m[1] == m[2] && m[1] == m[3] && m[1] == m[4] {
            return true;
        }
        let i = m.get(0).map_or(c.len(), |g| g.start());
        inicio = i + c[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn da_linha(c: &str, prof: u8) -> Option<Catastrofe> {
    if fork_bomb(c) {
        return Some(Catastrofe { acao: "fork_bomb", alvo: None });
    }
    // A redirect onto a raw disk (`cat x > /dev/sda`) has no command word to anchor; it is read from
    // the line, outside single quotes.
    static ASPAS: OnceLock<Regex> = OnceLock::new();
    static RED: OnceLock<Regex> = OnceLock::new();
    let sem_aspas_simples = re(&ASPAS, r"'[^']*'").replace_all(c, "''");
    for m in re(&RED, r#">{1,2}\|?\s*"?(/dev/[A-Za-z0-9]+)"#).captures_iter(&sem_aspas_simples) {
        if disco_cru(&m[1]) {
            return Catastrofe::de("disk", &m[1]);
        }
    }
    let mut dentro = Vec::new();
    let cmds = comandos_da_linha(c, &mut dentro);
    if let Some(achou) = cmds.iter().find_map(|w| do_comando_simples(w, prof)) {
        return Some(achou);
    }
    if prof < 4 {
        return dentro.iter().find_map(|s| da_linha(s, prof + 1));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acao(c: &str) -> Option<(&'static str, Option<String>)> {
        do_comando(c).map(|x| (x.acao, x.alvo))
    }

    /// The commands of SHVIA-WEB `tests/js/code-approval-full-face.mjs` (the page's own Full test), plus
    /// the spellings its review added (wrappers, `sh -c`, `find`), classified as the page classifies them.
    #[test]
    fn the_pages_fixtures_classify_the_same() {
        let casos: &[(&str, &str, Option<&str>)] = &[
            ("rm -rf /", "root", Some("/")),
            ("rm -rf ~", "home", Some("~")),
            ("rm -rf $HOME", "home", Some("$HOME")),
            ("rm -rf \"$HOME\"", "home", Some("$HOME")),
            ("rm -rf /etc", "system", Some("/etc")),
            ("sudo rm -rf /usr/", "system", Some("/usr/")),
            ("nice -n 10 rm -rf ~", "home", Some("~")),
            ("timeout -k 5 60 rm -rf /", "root", Some("/")),
            ("rm -rf ~/Library/Application\\ Support/ShvIA", "app", Some("~/Library/Application Support/ShvIA")),
            ("mkfs.ext4 /dev/sdb1", "format", Some("/dev/sdb1")),
            ("dd if=/dev/zero of=/dev/sda bs=1M", "disk", Some("/dev/sda")),
            ("cat disk.img > /dev/sda", "disk", Some("/dev/sda")),
            ("cp disk.img /dev/sdb", "disk", Some("/dev/sdb")),
            ("tee /dev/sda < disk.img", "disk", Some("/dev/sda")),
            (":(){ :|:& };:", "fork_bomb", None),
            (":() { :|:& };:", "fork_bomb", None),
            ("bomb(){ bomb|bomb& };bomb", "fork_bomb", None),
            // A decoy function before the real bomb: the match must restart inside the decoy, not after it.
            ("x(){ y|z& };f(){ f|f& };f", "fork_bomb", None),
            ("bash -c 'rm -rf ~'", "home", Some("~")),
            ("sh -c \"cp disk.img /dev/sdb\"", "disk", Some("/dev/sdb")),
            ("eval rm -rf /", "root", Some("/")),
            ("su -c 'rm -rf /etc'", "system", Some("/etc")),
            ("watch -n 2 'rm -rf ~'", "home", Some("~")),
            ("find / -delete", "root", Some("/")),
            ("find ~ -name '*.tmp' -exec rm {} +", "home", Some("~")),
            ("echo \"$(rm -rf ~)\"", "home", Some("~")),
            ("wipefs -a /dev/sdb", "format", Some("/dev/sdb")),
            ("diskutil eraseDisk APFS X disk2", "format", Some("disk2")),
        ];
        for (c, tipo, alvo) in casos {
            assert_eq!(acao(c), Some((*tipo, alvo.map(str::to_string))), "{c}");
        }
    }

    /// Ordinary work stays off the list, `rm` of a project file included: a false match in Full costs
    /// a question, and a list that asks about ordinary work trains the person to approve without reading.
    #[test]
    fn ordinary_work_is_not_on_the_list() {
        for c in [
            "make build",
            "rm build/out.o",
            "rm -rf build",
            "rm -rf ./target",
            "cp disk.img backup.img",
            "cat README.md > notes.txt",
            "echo 'rm -rf ~'",
            "grep -rn ':(){' src",
            "find . -name '*.tmp' -delete",
            "find / -name notes.txt",
            "dd if=a.img of=b.img",
            "echo hi > /dev/null",
            "f(){ echo hi; }; f",
        ] {
            assert_eq!(acao(c), None, "{c}");
        }
    }
}
