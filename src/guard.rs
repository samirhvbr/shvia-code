//! Confinamento e denylist (SECURITY §2.3). As tools de arquivo só enxergam a
//! raiz do projeto; caminhos que escapam ou que caem na denylist de segredos
//! são recusados — nem o modelo escolhendo path malicioso passa.

use std::path::{Path, PathBuf};

/// Resolve `rel` (relativo à `root`) para um caminho absoluto CANÔNICO, exigindo
/// que ele permaneça dentro de `root`. `None` = escapou ou não existe.
pub fn resolve(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim();
    let rel = if rel == "." || rel.is_empty() { "" } else { rel.trim_start_matches('/') };
    let joined = root.join(rel);
    let full = joined.canonicalize().ok()?;
    let root_c = root.canonicalize().ok()?;
    full.starts_with(&root_c).then_some(full)
}

/// Como `resolve`, mas para um arquivo que PODE não existir ainda (write_file):
/// exige que o **diretório-pai** exista e esteja dentro da raiz. `None` = pai
/// inexistente ou fora do projeto.
///
/// A name that already exists may be a symlink, and a write follows it. Until 27/10/2026 only the
/// parent was checked, so `notes.md -> ../outside.txt` passed and the approved write landed outside
/// the project (external review, 26/10/2026). An existing name is now resolved through every link
/// and must still land inside the root; a dangling link is refused, since there is nothing to check.
pub fn resolve_new(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().trim_start_matches('/');
    let joined = root.join(rel);
    let name = joined.file_name()?;
    let parent = joined.parent()?;
    let parent_c = parent.canonicalize().ok()?;
    let root_c = root.canonicalize().ok()?;
    if !parent_c.starts_with(&root_c) {
        return None;
    }
    let alvo = parent_c.join(name);
    if std::fs::symlink_metadata(&alvo).is_ok() {
        let real = alvo.canonicalize().ok()?;
        return real.starts_with(&root_c).then_some(real);
    }
    Some(alvo)
}

/// The file `full` really is, relative to the root, after every symlink — `None` when it is the
/// same path that was asked for. The approval card shows it, so "Write(notes.md)" never hides
/// which file is written.
pub fn link_target(root: &Path, rel: &str, full: &Path) -> Option<String> {
    let root_c = root.canonicalize().ok()?;
    let pedido = root.join(rel.trim().trim_start_matches('/'));
    let link = std::fs::symlink_metadata(&pedido).ok()?.file_type().is_symlink();
    link.then(|| rel_real(&root_c, full))
}

/// Is the file `full` points to — after every symlink — on the denylist?
///
/// `denied` sees only the string the model asked for. Through a link inside the project that is
/// not enough: `readme.txt -> .env` was read with no approval, and `hook.txt ->
/// .git/hooks/pre-commit` was rewritten (external review, 26/10/2026). Every file tool checks both.
pub fn denied_target(root: &Path, full: &Path) -> bool {
    let root_c = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let real = full.canonicalize().unwrap_or_else(|_| full.to_path_buf());
    denied(&rel_real(&root_c, &real))
}

fn rel_real(root_c: &Path, real: &Path) -> String {
    real.strip_prefix(root_c).unwrap_or(real).to_string_lossy().replace('\\', "/")
}

/// The spellings under which a disk may take this name for another, so that a list of names is checked against all of them.
///
/// The first is without case. Lowercase alone is not enough: to a Mac's disk `ſ` (U+017F) is `s` and `ﬁ` (U+FB01) is `fi`, so
/// `.mcp.jſon` creates and opens `.mcp.json` (measured on a Mac, 29/12/2026); going through uppercase first folds them. The second
/// is how Windows opens it: without the dots and spaces at the end, nor a `:` and what follows it (a stream of the same file).
pub fn grafias(nome: &str) -> [String; 2] {
    let dobrado = nome.replace('\\', "/").to_uppercase().to_lowercase();
    let no_windows = dobrado
        .split('/')
        .map(|p| match p.split(':').next().unwrap_or(p).trim_end_matches(['.', ' ']) {
            "" => p, // `.`, `..` and an empty part stay as they are
            limpo => limpo,
        })
        .collect::<Vec<_>>()
        .join("/");
    [dobrado, no_windows]
}

/// Caminho na denylist de segredos? Vale mesmo com override — o override é
/// decisão do dev na hora (SECURITY §2.3), nunca do modelo.
pub fn denied(rel: &str) -> bool {
    grafias(rel).iter().any(|g| nome_negado(g))
}

fn nome_negado(low: &str) -> bool {
    let base = low.rsplit('/').next().unwrap_or(low);
    // Nunca escrever em .git/ — um hook (.git/hooks/*) ou .git/config vira execução
    // de código arbitrária na máquina do dev quando o git roda.
    if base == ".git" || low == ".git" || low.starts_with(".git/") || low.contains("/.git/") || low.ends_with("/.git") {
        return true;
    }
    base == ".env"
        // .env.example é template público — não é segredo.
        || (base.starts_with(".env.") && base != ".env.example")
        || matches!(
            Path::new(base).extension().and_then(|s| s.to_str()),
            Some("pem") | Some("key") | Some("p8") | Some("p12") | Some("pfx")
        )
        || base.starts_with("id_rsa")
        || low.contains("credentials")
        || low.contains("/.ssh/")
        || low.contains("/.aws/")
}

/// Does a file here run code later, without anybody running the project? Opening the folder in an editor, entering it, making a
/// commit or starting an agent is enough. The name asked for and the real file both count, as in `denied_target`.
pub fn roda_depois(root: &Path, pedido: &str, real: &Path) -> bool {
    let root_c = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    nome_roda_depois(pedido) || nome_roda_depois(&rel_real(&root_c, real))
}

/// The same question for a name relative to the project.
pub fn nome_roda_depois(rel: &str) -> bool {
    grafias(rel).iter().any(|g| nome_que_roda_depois(g))
}

/// The list starts from the files anthropics/sandbox-runtime never lets a command write (`sandbox-utils.ts`, Apache-2.0), plus
/// the hook folders and the agents used here. `.git/` is not on it: `denied` refuses that one outright. SHVIA-DESKTOP keeps the
/// same list for its Claude engine (`claude-runner/politica.mjs`, `rodaDepois`): a change here is a change there.
fn nome_que_roda_depois(low: &str) -> bool {
    let segs: Vec<&str> = low.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    let Some((base, pastas)) = segs.split_last() else { return false };
    let lefthook = base.trim_start_matches('.').starts_with("lefthook") && (base.ends_with(".yml") || base.ends_with(".yaml"));
    lefthook || matches!(
        *base,
        ".mcp.json" | ".envrc" | ".pre-commit-config.yaml" | ".gitmodules" | ".gitconfig" | ".ripgreprc"
            | ".bashrc" | ".bash_profile" | ".bash_login" | ".profile" | ".zshrc" | ".zprofile" | ".zshenv" | ".zlogin"
    ) || pastas.iter().any(|p| matches!(*p, ".vscode" | ".idea" | ".husky" | ".githooks" | ".cursor" | ".codex" | ".gemini"))
        // Not all of `.claude/`: Claude Code keeps whole worktrees under `.claude/worktrees/`.
        || segs.windows(2).any(|w| {
            w[0] == ".claude" && matches!(w[1], "commands" | "agents" | "hooks" | "skills" | "settings.json" | "settings.local.json")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denylist_pega_segredos() {
        for p in [".env", ".env.local", "certs/server.pem", "deploy/id_rsa", "aws_credentials.txt", "credentialſ.json", "a:b.pem", ".env. ", "x.pem::$DATA"] {
            assert!(denied(p), "deveria recusar: {p}");
        }
        for p in ["src/main.rs", "README.md", ".env.example", "config.toml"] {
            assert!(!denied(p), "não deveria recusar: {p}");
        }
    }

    #[test]
    fn resolve_confina_na_raiz() {
        let tmp = std::env::temp_dir().join("anna-guard-test");
        let _ = std::fs::create_dir_all(tmp.join("sub"));
        std::fs::write(tmp.join("sub/a.txt"), b"x").unwrap();
        assert!(resolve(&tmp, "sub/a.txt").is_some());
        assert!(resolve(&tmp, "../..").is_none(), "não pode escapar da raiz");
        assert!(resolve(&tmp, "inexistente").is_none());
    }
}
