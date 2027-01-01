# SHVIA-CODE — Decisões (ADRs)

> **Reading these records today (2026-10-15):** dated ADR text preserves the decision
> at that time. The executable name `anna` does not assign an Anna chat persona.
> Both local and `--json --tools host` runners are implemented in this repo; the
> historical ADR-002 proposal is not a claim that host integration remains unbuilt.
> See [architecture](arquitetura-cli.md) for current boundaries and external-host proof.

Formato ADR. Não relitigar direção já decidida dentro de um how-to — linkar o ADR.

---

## ADR-001 — Nasce o SHVIA-CODE: CLI `anna` em Rust, loop no cliente, sobre o gateway ShvIA

- **Data:** 08/07/2026 · **Status:** Aceito
- **Contexto:** A Blue3 quer "um Claude Code do ShvIA": agente de código no
  terminal usando a infra própria. O commit `Drivers` do SHVIA-WEB (06/07)
  colocou **tool-calling nos 3 drivers** (`ToolCall`, `onToolCall`,
  `tools`/`tool_choice` no `ChatService`) — falta só expor na borda HTTP. O
  resto (auditoria, quotas, custo real/estimado, LGPD `maskOutboundPii` +
  `data_locality`, API key, BYOK) já existe e é herdado.
- **Decisões (travadas com o Samir em 08/07):**
  1. **Repo próprio `SHVIA-CODE`**; comando **`anna`** (persona do ShvIA).
  2. **Stack Rust** — binário único sem runtime, distribuição trivial, casa já
     domina (Tauri/SSHVTERM). Alternativas TS/PHP descartadas (runtime/
     distribuição).
  3. **Modelos livres (D6)** — o dev usa qualquer perfil que já tem no ShvIA
     (default = o do painel; troca via `/model`), sem flag/fricção extra no
     CLI. Guardrails LGPD do gateway continuam valendo server-side,
     automáticos. Sigilo total = escolher perfil on-prem.
  4. **Loop agêntico no cliente** (como o Claude Code): o CLI orquestra; tools
     executam **localmente** com gates (leitura auto; escrita diff+confirmação;
     bash allowlist/confirmação; destrutivo sempre confirma — padrão provado na
     aba Agente do SShvTerm). Servidor stateless de ferramentas.
  5. **Endpoint dedicado** `POST /api/v1/code/chat` no SHVIA-WEB (SSE; aceita
     `messages[]` com `role=tool`, `tools[]`, `tool_choice`) — system prompt e
     gate de acesso próprios, sem arriscar o `/chat` do painel.
  6. **Auth = API key** existente do ShvIA; sessões **locais** no v1.
- **Consequências:** o trabalho novo = CLI Rust + 1 endpoint. Fases C0–C5 no
  [escopo](../.continue/escopo-projeto.md); o **C0 (spike) mede a qualidade de
  tool-calling dos modelos** antes de investir no resto. Riscos e não-objetivos
  idem no escopo.

---

## ADR-002 — C5: motor embutível (NDJSON) e como plugar na aba Agente do SShvTerm

- **Data:** 09/07/2026 · **Status:** Parcial — o motor NDJSON está **Aceito e
  codado** (0.5.0); a escolha do **modelo de execução** (A vs B) está **Proposta**,
  aguardando OK antes de tocar no `SSHVTERM-DESKTOP`.
- **Contexto:** o C5 quer "o mesmo motor do `anna` movendo a aba Agente do
  SShvTerm". Ao mapear o `~/x/SSHVTERM/SSHVTERM-DESKTOP` (branch `claude/ai-agent-vm-access-dkzii2`)
  descobrimos que a aba Agente **já é um agente completo**, e **em Python** (não
  Rust): um **sidecar** (WebSocket JSON-RPC) com providers (Anthropic/OpenAI/SHVIA),
  **engine de política** allow/ask/deny, detecção de destrutivo, **redação de
  segredos** (fail-closed), **diálogo de aprovação** (⚙ "quer rodar um comando" →
  Aprovar/Negar) e — crucial — **execução no terminal VISÍVEL / host SSH** (PTY
  injection + exec remoto), com auditoria. A casca Rust (`gui/src-tauri`) só sobe o
  sidecar. Seam limpo identificado: um **provider externo** no sidecar
  (`sidecar/agent/providers/external.py`) que spawna um binário e consome eventos.
- **Decisão 1 (Aceita):** o motor do `anna` vira **embutível** por um trait
  `Frontend` (render de eventos + decisão de aprovação) com dois impls: `Ui`
  (terminal ANSI+stdin, comportamento intacto) e **`JsonSink`** (`anna --json`,
  NDJSON bidirecional pelo stdio). As ferramentas deixaram de imprimir direto —
  montam um `Preview` e o frontend renderiza. Contrato: [embedding.md](embedding.md).
- **Decisão 2 (Proposta) — quem executa as ferramentas:**
  - **A · `anna` executa (local):** o loop roda as tools na máquina do `anna` e
    emite `gate_request` pra aprovação. É o `--json` atual. Bom pra embutir local
    (GUI simples, CI). **Ruim pro SShvTerm**: o `bash` rodaria na máquina do sidecar,
    não no **terminal visível / host SSH** que é todo o valor do SShvTerm — e
    ignoraria a política/PTY/auditoria que já existem lá.
  - **B · `anna` PROPÕE, o SShvTerm executa:** o `anna` emite `tool_call` como
    proposta (não executa) e recebe o `tool_result` de volta pelo stdin; o sidecar
    roda via a **máquina que já tem** (política allow/ask/deny + PTY/SSH + redação +
    auditoria). O `anna` é o **cérebro**; o SShvTerm são as **mãos, no lugar certo**.
  - **Recomendação:** **B para o SShvTerm** (reusa exec/política/host-remoto/auditoria,
    zero duplicação), mantendo **A** como default pro embed local. B exige um modo
    novo no `anna` — `--tools host` (propõe-e-espera) — sobre uma abstração
    `ToolRunner` (local vs delega-ao-host). Isso é **C5.2**, e o lado Python
    (`external.py` no sidecar) é **C5.3**.
- **Consequências:** C5.1 (motor NDJSON) fecha sem tocar no SShvTerm. A ponte real
  (C5.2 `ToolRunner`/`--tools host` no `anna` + C5.3 provider no sidecar) só começa
  após o OK do modelo B — e mexe na branch ativa do `SSHVTERM-DESKTOP`, então entra
  como trabalho combinado, não silencioso.

---

## ADR-003 — Pipeline de papéis (`/plano`): arquiteto → dev aprova → executor → revisão

- **Data:** 31/07/2026 · **Status:** Aceito (v0 codado, 0.9.0)
- **Contexto:** o turno normal da Anna é um modelo fazendo tudo no mesmo
  contexto: entender, planejar, editar e conferir. Funciona bem no pequeno e
  degrada no médio — planejamento raso vira execução errada, e não há ninguém
  conferindo o diff contra o que foi combinado. O `traycer` (clonado em
  `~/x/SHVIA/traycer` como referência) resolve isso quebrando o trabalho em
  fases; o que faz aquilo funcionar não é a escolha de modelo por fase, é o
  **contrato entre as fases**.
- **Decisão 1 — papéis com artefato tipado, não roteador.** Três papéis
  (arquiteto/executor/revisor); o que atravessa a fronteira é `Plano` ou
  `Veredito` validado por schema, nunca o histórico bruto. Contexto não viaja
  entre papéis: cache de prompt é escopado por modelo, então repassar histórico
  pagaria cache frio sem ganhar nada. Schema inválido faz a fase falhar alto
  (com uma segunda tentativa levando o erro de volta pro modelo) em vez de
  degradar em silêncio na fase seguinte.
- **Decisão 2 — a tabela papel → (perfil, esforço) é ESTÁTICA**, no `config.toml`
  (`[elenco.*]`). Um modelo-roteador classificando o pedido seria mais uma
  chamada paga, erraria a classificação e não daria pra auditar. Estático é
  grátis, versionável e visível no `anna config`. Esforço entra como segunda
  dimensão porque é mais barato que trocar de perfil.
- **Decisão 3 — só-leitura por construção.** `runner::SomenteLeitura` filtra as
  ferramentas do arquiteto e do revisor **e** recusa a chamada se o modelo
  insistir. Não é instrução de prompt: eles não escrevem porque não têm como.
  `bash` fica fora da lista (comando que lê e comando que grava entram pela mesma
  porta).
- **Decisão 4 — dois gates de revisão, o barato primeiro.** Gate 0
  determinístico (clippy/testes) antes do gate 1 (revisor-modelo): rodar um
  modelo num diff que nem compila é pagar pra ouvir o que o compilador já disse
  melhor. O gate 0 só executa comando que o `bash` já auto-aprovaria
  (`Policy::Auto`) — não pode virar porta dos fundos pra rodar comando sem o dev
  ver, o que contraria a regra de produto "nada roda sem o dev ver".
- **Decisão 5 — o revisor julga contra o PLANO, não "revisa o código".** Os
  `aceite` de cada passo são a régua. Pergunta aberta sempre acha mais uma coisa
  e o loop não converge. Freios contra ping-pong: teto de 2 voltas por gate e
  dedup por achado (`passo_id|aceite_violado`).
- **Decisão 6 — o gate humano fica no plano, e `plano_errado` para o pipeline.**
  Replanejar no meio do voo é caro, lento e tira o dev do fio — e ele está
  sentado ali. Fechar o loop de volta no arquiteto fica pro v1, se a prática
  mostrar que vale.
- **Consequências:** três módulos novos (`orquestrador`, `plano`, `papel`), um
  decorador em `runner`, e `agent::run_turn` passa a devolver o texto final do
  turno (o REPL descarta; as fases que produzem artefato precisam). Nada muda no
  caminho normal da Anna. Escopo do v0 e o que falta: [orquestrador.md](orquestrador.md).

---

## ADR-004 — The terminal's look: restyle the output, keep `rustyline`, one module owns the escape codes

- **Data:** 30/09/2026 · **Status:** Aceito (entregue em 0.12.3 a 0.12.6; a etapa 5, o compositor de entrada, segue em aberto)
- **Context:** the owner asked for `anna` to look more like Claude Code or Codex, "the look
  first, features later". What was there: ANSI escape codes written by hand in four modules
  (`ui.rs`, `render.rs`, `diff.rs`, `stats_term.rs`), no test for a terminal, no `NO_COLOR`, no
  width, no progress while the model works, tool calls shown as raw JSON, approvals answered by
  typing a letter and Enter. Colour leaked into pipes: `anna -p ... | tee log` carried the codes.
- **Decision 1 — Claude Code is the reference.** Owner's answer on 30/09/2026, among Claude
  Code, Codex and a hybrid. The vocabulary of the product already matched (`tools`, diff plus
  confirmation), and the README's promise is "the Claude Code experience". Concretely: a
  welcome box, `●` for an action, `⎿` for its result, a spinner with elapsed time, diffs with
  line numbers and a coloured background, approvals as a list picked with the arrow keys.
- **Decision 2 — restyle what `anna` prints; do not build a full-screen interface.** The output
  stays in the terminal's own scrollback (no alternate screen), so copying and scrolling keep
  working, and the prompt stays `rustyline`. `ratatui` is **not** adopted now: a composer of its
  own (input box, `/command` autocomplete, fixed status bar) would replace `rustyline` and have
  to coexist with streaming and with the approval gates, for a gain the owner can judge only
  after seeing the rest. It is stage 5 and is reopened by a new ADR if the restyle is not enough.
- **Decision 3 — `term.rs` is the only place that writes an escape code.** It decides once
  what the terminal supports: colour is written only when stdout is a terminal and `TERM` is not
  `dumb`, `FORCE_COLOR` forces it, `NO_COLOR` (no-color.org) wins over both. The decision is a
  pure function of the environment, tested without a terminal. Everything else asks `term`.
- **Decision 4 — `--json` does not change, and `-p` keeps its information.** Without colour the
  output carries the same information in the same order, with no escape codes; the marks are
  Unicode (`●`, `⎿`) and blank lines between blocks appear only on a terminal. What `-p | cmd`
  used to print as `ANNA` and `⚙ tool(json)` is now `●` and `● Tool(arg)`: whoever parsed those
  lines was parsing decoration. The `--json` host (SHVIA-DESKTOP, SShvTerm) talks through
  `JsonSink`, a different `Frontend`, which this work does not touch.
- **Dependencies.** `crossterm` (already planned in `arquitetura-cli.md` §3: width, raw mode and
  keys for the approval menu) and `unicode-width` (already in the tree through `rustyline`: the
  visible width of a line, for boxes, tables and the diff background). Each enters in the
  version that uses it, and `cargo audit` gates each one.
- **Consequences:** four deliveries, one subject each — the base (0.12.3), the turn's output
  (0.12.4), diff and approval (0.12.5), markdown (0.12.6). The ruler `arvore_da_doc_bate_com_src`
  requires every new `src/*.rs` to be in `arquitetura-cli.md` §2.

## ADR-005 — A session «Sempre» never covers the catastrophic short list, and the policy is not promoted

- **Data:** 04/12/2026 · **Status:** Proposto (0.16.9, PR for review)
- **Context:** the ShvIA Web Code page has an Approval Full level that approves ordinary work by
  itself and, since 03/12/2026, asks the person before a short list of catastrophic actions, on
  that request's own card (SHVIA-WEB `acaoCatastrofica`). The page decides every card; `anna` only
  sends `gate_request`. But `anna` remembers the person's «Sempre» (decision `always`) per tool
  name, and a remembered `bash` released every later `confirm` command without a `gate_request`.
  Measured on 04/12/2026 with `tests/full_confirmation.rs` on 0.16.8: after a «Sempre» on
  `make build` in Edit, `cp disk.img /dev/sdzz9` ran three times in Full with no card, and in a
  Plan turn `make lint` ran although the page refuses every command there. The engine is never told
  the level (the Desktop spawns `anna --json --tools local`; a select change sends nothing).
- **Decision 1 — `anna` carries the page's list and never lets a session «Sempre» cover it.** The
  request goes to the host, which knows the level. No level signal is needed for this.
- **Decision 2 — the policy is not promoted to `Policy::Always`.** `Policy::Always` is the engine's
  "ask every time", and the page treats a request marked `always` as destructive at every level.
  The owner decided (03–04/12/2026) that the catastrophic floor belongs to Full alone: Manual, Edit
  and Auto keep their own rules for it. So the request stays `confirm` and gains an informational
  `catastrophic` field.
- **Decision 3 — `plano: true` on the `user` line suspends the session «Sempre» for that turn.**
  The page already sends it on every Plan turn; `anna` ignored it.
- **Consequences:** two copies of one list, kept equal by hand (the page's and `src/catastrofe.rs`);
  on 04/12/2026 the two agreed on 145 commands (111 on the list), compared by running the page's
  function itself. A change to the page's list is a change here. The terminal's `t` follows the
  same rule. Left open: a «Sempre» still outlives the level it was given in (measured: Manual after
  Edit), which needs the host to tell `anna` its level — closed by ADR-006 (0.17.0).

## ADR-006 — The host tells `anna` its approval level, and a remembered «Sempre» applies only under Edit

- **Data:** 04/12/2026 · **Status:** Proposto (0.17.0, PR for review, with a companion SHVIA-WEB change)
- **Context:** ADR-005 left a gap open. The ShvIA Code page offers «Sempre» only in Edit, and the
  owner's product rule (04/12/2026) is that it holds for that scope, session and project **while Edit
  is on**: leaving Edit, the selected level's policy applies; coming back to Edit in the same session
  and project, the grant may be reused. `anna` remembered the grant per tool name for the whole
  process and was never told the level, so after Edit → Manual the remembered `make lint` ran with no
  card (measured with `tests/full_confirmation.rs` on 0.16.9, run 2, step `m1`).
- **Decision 1 — a host line, `{"type":"approval","level":…}`,** applied by the stdin reader at once
  and never queued (as `credential`). The page sends it at spawn, when it takes a session back and on
  every change. A line, not a spawn flag: the level changes during the process's life, and a flag is
  fixed at spawn (the same reason ADR-005 gave for not using the runners' `--aprovacao`).
- **Decision 2 — the grant applies only while the told level is `edit`,** and is kept (not cleared)
  when the level changes, so a return to Edit reuses it. Clearing it on every switch would break the
  owner's "may be reused"; scoping it to Edit needs no new state per level.
- **Decision 3 — no level, no grant.** A process never told a level (an older page, the Workspace
  relay, SShvTerm, a CI script), or told one it does not know, sends every `confirm` request to the
  host. The safe side of not knowing is asking the one that knows; the cost is more cards with a host
  that does not send the level.
- **Consequences:** the engine and the page must ship in order — the page first (an older engine
  ignores the line), then a Desktop that bundles `anna` 0.17.0. A new engine with an old page asks
  more, it never runs more. The terminal is unchanged. The Workspace relay drops the line today, so a
  Workspace project gets the "no level" behaviour until that relay accepts it.

## ADR-007 — A command that runs with no card runs isolated from the person's files (Linux)

- **Data:** 29/12/2026 · **Status:** Proposto (0.18.0, PR for review)
- **Context:** `make test`, `npm test|run`, `cargo …`, `phpunit` and `pytest` run with no card, by decision: the person trusts the
  scripts of the project they opened. What those scripts run also comes from whoever wrote the dependencies. Measured on
  29/12/2026 with `anna` 0.17.0, a made-up project and a listener on the same machine: with no card, `make test` read a secret outside
  the project, wrote outside it, planted a git hook and a task of the editor, and sent the secret away.
- **Decision 1 — what nobody approves runs isolated, and what a person approves runs as approved.** The automatic list keeps running
  with no card. A card, a remembered «Sempre» and Full are a person's yes, and are not isolated.
- **Decision 2 — the home folder is hidden, and what builds need is listed.** Not the other way round: the first draft hid 75 known
  places, and one real home had more than ten others with a key in them, besides the `.env` of every other project. The network is open,
  so what can be read can be sent. A tool missing from the list fails aloud, and `sandbox_read` or a card solves it; a secret missing
  from a list leaks in silence.
- **Decision 3 — the whole `.git` is read-only.** Protecting the hooks and the config is not enough: a `.git/commondir`, or a repository
  inside the project put in the index, makes the person's next `git status` run code (both measured). For the same reason the
  `.git` of each submodule is read-only too. Nothing on the automatic list writes there.
- **Decision 4 — an empty folder holds the place of what is missing, until nothing can use it.** With no `.vscode` in the project, a command
  would make `.vscode/tasks.json`. What covers that place needs a folder under it, in the real project, and goes away with that folder, for
  everybody at once. So each `anna` locks the folders that its command needs, and the last one out takes them away, after it killed
  everything the command left running and saw it end (`src/fim.rs`). The lock is on the folder itself, so that it does not depend on
  the user nor on `TMPDIR`. The review of 30/12/2026 found that another `anna` that ended first opened the place; measuring it showed that a
  single one did too: bubblewrap ends before what is inside, and a task of the editor was planted by 33 of 40 commands that the time
  limit stopped. A hostile command also kept `anna` waiting 40 seconds past the limit. Only folders are held: an empty `.mcp.json` or
  `AGENTS.md` would be read by whoever opens the project meanwhile.
- **Decision 5 — leaving asks, once for each line and session.** `outside_sandbox: true` turns the request into `Policy::Always`, so that
  neither a remembered «Sempre» nor the page's Auto answers it: the model asks because of what the project printed. The yes is good for
  that exact line until the process exits. A suite that needs Docker would otherwise ask at every run, and a question that always comes
  is one that nobody reads.
- **Decision 6 — where there is no isolation, commands run as before, and `anna` says so once.** bubblewrap is not a requirement of the
  product, and refusing the automatic list without it would send everything to cards. When the isolation exists and fails for one
  command, that command does not run.
- **Decision 7 — `anna` never starts a program that the project brings.** It calls `git` before every isolated command and `kill` at the
  time limit, outside and with nobody asked. With a folder of the project in the PATH, as `PATH_add node_modules/.bin` leaves it, the
  `git` that one command planted there ran outside on the next one (found in review; here, in 5 of 6 arrangements of root, subfolder and
  worktree kept inside the repository). So its programs come only from folders outside the repository, and so do the helpers that `git`
  looks for in the PATH (`src/subprocess.rs`). A command that only reads gets the system's `ls` for the same reason. The code of
  the project, and what a person approved, get the PATH of the person: that one is their choice.
- **Decision 8 — git counts as code of the project.** To see whether a file changed it runs the filters that the person configured, and one of
  them can be a file of the project (`filter.x.clean = ./tools/clean.sh`), which an isolated command can change. So `git_status` and
  `git_diff` run isolated, like `git status` in `bash`, and `git_commit` stages only after the yes (found in review).
- **Not covered, and known:**
  - The network, which also closes the abstract sockets: with it open, an X11 desktop answers an isolated command (measured), which can
    see the screen and type. Closed in 0.19.0 ([ADR-008](#adr-008--what-runs-with-no-card-has-a-network-of-its-own-and-the-person-opens-the-rest-linux)).
  - What is outside the home folder, and the project's own `.env`.
  - The project itself stays writable: what a command leaves in it can run when the person runs the project.
  - A file that runs code later or instructs an agent, where there was none, unless it is in a folder of decision 4: `.mcp.json`, `.envrc`,
    `AGENTS.md`, `.husky/`. And all of them below the top of the project (`packages/a/.vscode/tasks.json`).
  - A protected name that is a symbolic link can be swapped for another file.
  - A protected file that somebody replaces from outside while a command runs: an editor that saves with a rename, `git checkout`. What
    covered it goes away with the old one, and the command can write to the new one until it ends (measured).
  - The picture that `anna` takes before a write that the person approved, or a remembered «Sempre» did (`checkpoint.rs`). Its `git add -A` needs to
    write in `.git`, so it runs outside, with a filter like the one of decision 8 when the person has one.
  - An `anna` that is killed (`kill -9`) takes its command with it, and does not wait for it. The empty folders stay, and the next one
    takes them away.
  - What the page's Auto level approves by its own rules. It reaches `anna` as an approval; telling them apart needs a page change.
  - macOS and Windows.
- **Where it comes from:** the use of bubblewrap, and the list of files a command must not write, follow
  [anthropics/sandbox-runtime](https://github.com/anthropics/sandbox-runtime) (Apache-2.0). It hides only what it is told to, and it can:
  its network is closed by default.
- **Consequences:** a host that confines `anna` by itself sets `SHVIA_SANDBOX=off` (the Workspace, before it takes this version). A
  Desktop package that brings this version should recommend `bubblewrap`. The page can give `outside_sandbox` a text of its own; until
  then it shows the card of a destructive command, with the reason written on it.

## ADR-008 — What runs with no card has a network of its own, and the person opens the rest (Linux)

- **Data:** 29/12/2026 · **Status:** Proposto (0.19.0, PR for review)
- **Context:** after ADR-007 a command with no card sees only the project, and could still send it away, the `.env` included. The same
  network reaches the other programs of the machine. One development machine had 78 ports open on `127.0.0.1`: Ollama, which fetches
  from whatever address it is given, a server that drives a browser, remote desktops. An X11 desktop listens on an abstract socket,
  which is no file to hide. On the other hand, tests do use one of those ports: the database.
- **Decision 1 — a network of its own, with nothing in it but the command.** The servers that a test opens work as before.
- **Decision 2 — the person opens a service of this machine, by the port, for the project, and it stays open.** The alternative was to
  leave `127.0.0.1` open by default, and that is a way out that takes no trick. It costs one question for each port and project. The
  answer is kept (`~/.shvia-code/ports.toml`) because a suite with a database runs all day, and an agent left working should not stop
  for it every morning. A port of the range that the system hands out is good for the session only: tomorrow it is another program's.
- **Decision 3 — what was missing is known, not guessed.** `anna` is the first program to run inside. It listens there where each service
  listens out here, hands those sockets to the `anna` outside, and becomes the command. The one outside answers, joins the two ends if
  that service is open, and otherwise hangs up and remembers. The kernel's own counters of that network say whether the command tried to
  leave it. So the card names the port and who listens there; the reason, on the same card, is written by the model.
- **Decision 4 — the model asks for one thing, and the person is asked for the least that fits.** `outside_sandbox: true` only counts
  after the command failed in there. The question is then about what that run tried: the ports; or the network, for that line, with the
  files still isolated; or, when it tried neither, to run outside, as in ADR-007. More than five services at once is not a question: a
  hostile test knocked on 60, the card listed them in one sentence, and one yes opened them all for the project (found in review). The
  person writes the one that the project uses in `sandbox_ports`.
- **Decision 5 — `/run` is out of sight as a whole.** ADR-007 covered a list of doors in it. With the network closed, whatever listens
  there is a way out too, the name resolver for one, so what is written is the list of what stays (Decision 2 of ADR-007).
- **Decision 6 — a service that listens on a file is closed wherever the file is.** No network of its own stops it: whoever sees the file
  reaches the service. Databases of some systems listen in `/var/lib`, and a project can have one inside it (found in review). `anna` reads
  in `/proc/net/unix` who listens on a file that stays in sight, puts a socket of its own over each, and the person opens it like a port.
  Some of the names there are relative (`./.overmind.sock`) and start from the folder that the program was in, so they are looked for in every
  folder that a program is in now, and in the project. The folders above each one cannot be moved by the command: one that moved
  `tmp/sockets` left the service open to the next command, which looked for it by the old name (found in review).
- **Not covered, and known:**
  - An open port is open for everything that runs with no card in that project.
  - Ports below 1024, such as a local web server on 80. Nobody can listen there from inside, so `anna` does not see them being tried: the
    connection is refused, and the way is to run outside.
  - Sockets of virtual machines (vsock), which no network of its own covers: in a virtual machine, WSL 2 included, a program may
    talk to the machine that runs it. sandbox-runtime refuses them with a seccomp filter.
  - A service that listens on a file and is not in the list of this machine's network when the command starts: one that a container opened in a
    folder it shares, or one that started later.
  - One whose file is not where its name says: the person or the service moved it; a folder in the name is a symbolic link inside the project, which
    a command can point elsewhere for the next one (measured); or the name is relative, and the program left that folder or belongs to
    another account. And one with a line break in its name, or a relative name that starts with `@`.
  - What is left in the project, and leaves later in a command that the person approved, or in a server of theirs that reloads when a
    file changes.
  - macOS and Windows.
- **Where it comes from:** closing the network and joining it to the outside through sockets follows
  [anthropics/sandbox-runtime](https://github.com/anthropics/sandbox-runtime) (Apache-2.0), which keeps relays inside (`socat`) and a proxy
  that asks for each site. Here the listening sockets go out, so nothing stays inside and there is nothing else to install.
- **Consequences:** about 25 ms more for each command that runs code (158 to 184, on a busy machine), and 70 µs more for each question to a database (measured, 108 to
  178). A build that downloads by itself fails: the command that only downloads (`cargo fetch`, `npm install`) asks, and what comes after
  stays isolated. A list of sites that are always allowed is not here; it needs a proxy, and no project asked for it yet.
