# ShvIA Code security guidelines

> Reviewed against the CLI source on 2026-10-15 and rechecked against 0.15.8 on
> 2026-11-05. This document separates implemented controls from required server behavior
> and known gaps. It does not certify live
> gateway policy, Windows ACLs or a packaged host.

## 1. Threat model

The agent reads project content, sends conversation/tool results to a model gateway,
and can execute local code. Relevant threats include prompt injection through repository
files, disclosure of source/secrets, destructive commands, exposed credentials or saved
sessions, excessive requests/cost, unsafe dependencies and an impostor gateway.

## 2. Client controls and limits

1. **Approval (A1, A3).** File writes show a diff and require confirmation. Shell commands
   use an automatic allowlist, confirmation for other commands, and always-confirm for
   classified destructive commands. Session approval (`t`) is per tool name: on a `bash`
   card it covers every later confirm-class shell command until `anna` exits, not only the
   command shown. The destructive classifier misses some spellings, which then fall to
   confirm and so under `t` ([tools](docs/ferramentas.md#bash--gate-auto-p-allowlist--confirm-p-resto--always-p-destrutivo)).
   Since 0.16.9 session approval never covers a command on the catastrophic short list
   (`src/catastrofe.rs`, the ShvIA page's Approval Full floor) nor any request of an NDJSON
   Plan turn: those reach the person or the host, with their policy unchanged. Since 0.17.0 an
   NDJSON host's session approval applies only while the host has told `anna` its level is
   `edit`; at any other level, or with no level told, every confirm request reaches the host
   ([embedding](docs/embedding.md#what-a-session-always-covers-0169-0170)). Terminal `-p`
   refuses confirmation gates, but automatic builds/tests can run project code and have
   side effects. JSON one-shot can still request/receive host approval. There is no yolo
   flag. These are classification/approval controls, not a guarantee that every destructive
   operation can be recognized. **Since 0.18.0, on Linux with bubblewrap, a command that nobody
   approved also runs isolated** (`src/isolamento.rs`, ADR-007): the home folder is out of sight
   except for development tools, the project's `.git` and files that run code later are read-only, and the
   sockets that run commands elsewhere (Docker, D-Bus, tmux) are out of reach. Since 0.19.0 it has a
   network of its own (`src/rede.rs`, ADR-008): the internet, the local network and the services of
   this machine are closed. More than that asks, and no session approval covers it. Approved commands
   are not isolated: it limits what a project's tests can take from the person and send away, and does
   not contain code written to get out ([limits](docs/ferramentas.md#isolation-of-what-runs-with-no-card-0180-linux)).
2. **Untrusted content (A1).** Tool output is conversation data, not permission to relax
   gates. Architectural/reviewer roles filter write/shell tools in code. Models can still
   follow malicious instructions in files; inspect proposed changes and commands. A write to
   an instruction file (`ANNA.md`, `AGENTS.md`, `CLAUDE.md`, `CLAUDE.local.md`) through
   `edit_file` or `write_file` always asks, session approval or not (0.15.4): it would
   persist into every later session's prompt. Since 0.17.1 the same goes for a file that runs
   code later without anybody running the project (`.vscode/`, `.mcp.json`, `.husky/`, an
   agent's settings; the list is `guard::roda_depois`). A shell command that writes such a file is
   classified like any other command. Since 0.16.3 known output options such as
   `git diff --output` and `tree -o` require confirmation, as do unquoted newlines
   and subprocess options such as `rg --pre`. Project scripts and configured Git
   clean filters still run, isolated since 0.18.0 when they run with no card on Linux, and with
   the caller's privileges otherwise.
3. **File paths and secrets (A2).** `read_file`, `grep`, `edit_file` and `write_file` check
   the requested path **and** the real file after every symlink against `guard::denied`;
   canonical path helpers constrain filesystem tools to the project, and a write to a name
   that already exists follows its links and must still land inside. Until 0.13.9 the `grep`
   tool did not apply the list at all, and a symlink inside the project reached denied files
   (external review, 26/10/2026). The denylist includes `.env`/`.env.*` except
   `.env.example`, private-key extensions/names, credential paths and `.git`. There is no
   interactive override in the file tools. **Coverage is still incomplete:** `list_dir` and
   `glob` show the names (not the contents) of denied files; recursive search in `bash`
   (`grep -r X .`, `rg X`) stays automatic and can print a line from a denied file; and an
   unquoted glob in a content-printing `bash` command asks, because the shell expands it
   after the argument check. The shell argument check is lexical and has further gaps,
   including a path glued to an option, symlinks, `.ssh/`/`.aws/` at the start of a
   relative path, private keys not named
   `id_rsa*`, and Git object paths (`git show REV:path`). Do not treat ignore rules or filename filters
   as secret containment. An approved shell command has the user's filesystem/network access. In an
   isolated one (item 1) a gap in the argument check reaches the project's files only.
4. **API key (A4).** Runtime authentication comes from nonempty `SHVIA_API_KEY` or
   `api_key` in the OS configuration directory; `anna config` reports the path and key
   presence without printing the key. Since 0.16.2 local subprocesses (including shell,
   Git hooks, checkpoint filters, plan verification and the stats launcher) start with an explicit
   list of environment variables for development tools. The list covers executable and user
   paths, locale, platform and toolchain settings, certificate paths and Git identity. Proxy
   settings pass through as endpoint origins with embedded authentication removed. Provider keys,
   `SHVIA_API_KEY`, `AI_MEMORY_TOKEN`, custom environment variables and agent sockets are outside
   the list. This boundary limits inherited environment variables. Commands still run with the
   caller's filesystem and process privileges, and a host that runs its own commands supplies its
   own environment policy.
   Use `anna config set-key` through stdin. Its
   positional key form exists but exposes the value to arguments/history. On Unix the
   setter applies `0600` to a temporary file before rename; it currently writes content
   before applying that mode, so a restrictive `umask` matters. Loaded config containing
   a key triggers a warning if group/other bits are set. There is no keychain or Windows
   ACL enforcement. Never put real keys in project examples, logs or reports.
5. **Local state (A5).** The REPL stores retained messages/tool results in
   `~/.shvia-code/sessions/`, applying directory/file modes `0700`/`0600` on Unix as
   best effort. Saves are not atomic and permissions are applied after file writes.
   Clear/age-based deletion is manual and has no confirmation. Headless/one-shot runs
   do not use the REPL autosave. Local storage does not mean conversation stays local:
   history and tool results are sent to the gateway for inference. Checkpoints and HTML
   exports are separate stores; Git checkpoints may include unignored local files.
6. **Transport (A8).** Gateway URLs require HTTPS except actual loopback HTTP for local
   development. URL comes from `--url`, `SHVIA_URL`, config or the compiled default.
   TLS uses rustls with normal certificate validation. This is not a provider-locality
   policy: selecting a cloud profile sends working content beyond the local machine.
   Optional memory hooks have a separate HTTPS/loopback guard and can export prompts,
   full tool arguments and result summaries to another configured service.
   Since 0.16.5 both HTTP clients refuse redirects, including same-origin redirects,
   so a response cannot forward credentials or conversation/hook content to another URL.
   Configure the final gateway or memory endpoint directly.
7. **Runtime limits (A6).** `max_voltas`/`SHVIA_MAX_VOLTAS` defaults to 100 model calls
   per turn, minimum 1. The interactive terminal can grant another batch; JSON ends the
   turn with a warning, after one closing request whose tool calls are never run (0.15.2).
   A stall guard (0.15.3) stops a turn earlier when the same call, arguments and result (or
   the same cycle of up to four calls) repeat five times; only the interactive terminal may
   let it go on. `bash_timeout`/`SHVIA_BASH_TIMEOUT` defaults to 120 seconds,
   with process-tree termination; 0 disables it. It applies to the shell tool, not every
   subprocess: the Git tools, checkpoint Git calls and pipeline verification use
   `Command::output()`, with no timeout and no reaction to a stop. File/search/output limits vary
   by tool and are not a global memory ceiling. HTTP streams and stdin approval/result
   waits have no explicit overall application timeout; since 0.14.0 the person can stop
   them (terminal Ctrl-C, host `cancel`), which also kills a running shell command's
   process tree, even with `bash_timeout = 0`.

## 3. Gateway and external-host boundary

`api.rs` sends a ShvIA user API key in `X-API-Key`, messages, tool definitions and optional
profile/effort. Provider inference, account access, rate limits, quotas, outbound PII
handling, data locality and inference audit are implemented/operated in **ShvIA Web**.
They must be checked there; client compilation cannot certify them. The CLI itself does
not mask arbitrary tool results before sending them, nor guarantee that all code secrets
are PII covered by a gateway masker.

`--json --tools host` delegates shell execution and approval to its host; the CLI's local
file guards are not a remote-host policy. Since 0.15.8 local NDJSON approval ignores a
decision whose `id` names another gate (with a `warn`); a decision without `id` is still
accepted for older hosts, so hosts should send the `id`. EOF, `exit` and `cancel` (0.14.0)
refuse a waiting local gate, but a host that leaves stdin open without answering can leave
it waiting.
See [embedding](docs/embedding.md) and the [review](docs/DOCUMENTATION-REVIEW-20261015.md).

## 4. Supply chain and build (A7)

Commit `Cargo.lock`; validate with `cargo test --locked`,
`cargo clippy --all-targets --locked -- -D warnings`, and locked release builds.
CI checks RustSec advisories. The installer requires `cargo-audit` and stops on a finding;
plain `build-local.sh` does not automatically run that audit. SHA-256 files verify
download integrity, not code signing/notarization or the safety of the executed project.
See [development and distribution](docs/DEVELOPMENT.md).

## 5. Data handling

Choose the gateway/profile appropriate to the source and data being processed. An
on-prem profile changes inference locality; it does not disable optional memory hooks,
filesystem persistence, external host logging, or network access by approved shell tools.
Session files, exported dashboards, checkpoint objects and service-side records have
different retention. Removing one does not remove the others. Do not include real
secrets or raw sensitive transcripts in reports or test fixtures.

## 6. Release acceptance

Validate guards, approvals, loop and shell limits, dependency checks, version carriers
and asset checksums. Then obtain installed terminal/host and authenticated gateway
evidence for the target platform. State which checks actually ran. Existing code findings
remain open until a separate implementation PR and appropriate regression tests address
them; documentation alone does not close those findings.

## 7. Vulnerability reporting

Do not publish sensitive reproductions publicly. Report privately to the repository
owner with affected version, safe reproduction and impact. Use synthetic data and keep
credentials out of issue/PR bodies. Source observations and decisions still requiring
reproduction are recorded in the private repository's
[documentation review](docs/DOCUMENTATION-REVIEW-20261015.md).
