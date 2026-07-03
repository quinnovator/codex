# Personal Fork Notes

This is quinnovator's personal fork of [openai/codex](https://github.com/openai/codex),
customized as a personal coding agent and distributed to all of my machines via my
personal Nix flake (darwin, NixOS, Ubuntu, and Windows hosts).

This file is the operating manual for the fork: branch strategy, how the agent is
architected, where to make changes (and where not to), and how it plugs into Nix.
It lives only on the `personal` branch and is intentionally a file upstream will
never create, so it can never cause rebase conflicts.

---

## 1. Branch strategy

| Branch | Role |
|---|---|
| `main` | **Pristine mirror of `upstream/main`** (openai/codex). Never commit here. |
| `personal` | Default branch. All customizations live here, rebased onto `main`. |

Remotes:

- `origin` → `git@github.com:quinnovator/codex.git` (this fork)
- `upstream` → `git@github.com:openai/codex.git`

### Nightly sync

`.github/workflows/sync-upstream.yml` (exists only on `personal`, which is the
default branch so its schedule runs) fast-forwards `origin/main` to
`upstream/main` nightly. The push is non-force: if `main` ever diverges, the job
fails red instead of overwriting anything. It can also be run manually:

```bash
gh workflow run sync-upstream.yml -R quinnovator/codex
```

### Picking up upstream changes

Upstream moves fast (~5+ commits/day). Rebase on your own schedule:

```bash
git fetch origin
git rebase origin/main personal
git push --force-with-lease origin personal
```

Conflict triage during rebase:

- Conflicts in files listed as "low churn" below: resolve normally.
- Conflicts in high-traffic core files: strongly consider dropping the local
  change and reimplementing it behind a cleaner seam (config, new module, new
  crate) instead.

### Rules for commits on `personal`

1. **Keep the diff vs `main` as small as possible.** Every changed upstream line
   is future rebase debt.
2. Prefer, in order: config-only change → new file/module/crate → edit to a
   low-churn upstream file → edit to a high-churn upstream file (last resort).
3. New personal-only files should be clearly ours (this file, new crates, new
   templates) so `git diff main...personal` stays legible.
4. Don't enable/modify upstream CI. Upstream workflows trigger on
   `pull_request` and `push` to `main` only, so pushes to `personal` don't burn
   Actions minutes. Keep it that way.

---

## 2. Architecture map (where behavior lives)

```
 frontends: tui/ (terminal UI) · cli/ · exec/ (headless) · sdk/ (TS+Py) · mcp-server/
      │            JSON-RPC via app-server(-protocol), or in-process
 app-server: translation layer used by TUI, IDE extensions, SDKs
      │            Op (submissions)  →   ←  EventMsg (events)     [codex-rs/protocol]
 codex-core: the actual agent
      ├─ session/turn loop      core/src/session/{mod,turn}.rs, tasks/
      ├─ prompt assembly        protocol/src/prompts/, core/templates/
      ├─ context & compaction   core/src/context/, context_manager/, compact.rs
      ├─ tool router/registry   core/src/tools/ (+ codex-mcp for MCP tools)
      ├─ model client           core/src/client.rs, model-provider*/
      └─ sandboxed exec         sandboxing/ (seatbelt/landlock/bwrap/windows)
```

The clean seam is `codex-rs/protocol`: frontends send `Op` variants, core streams
back `EventMsg` variants. **Agent behavior** changes go below that line;
**presentation** changes go above it.

Key flow of one turn (`core/src/session/turn.rs::run_turn`):
compaction check → inject skills/context fragments → hooks → sampling loop
(build prompt from history → stream model response → dispatch tool calls →
append results → repeat) → persist rollout (`~/.codex/sessions/` + SQLite).

---

## 3. Modification surfaces, ranked

### Tier 0 — config only (zero rebase cost) — always prefer

Managed in my Nix flake / home-manager as `~/.codex/config.toml`:

- **Instructions**: `instructions`, `model_instructions_file` (full replacement of
  base prompt), `developer_instructions` (append). Iterate on prompts here
  before ever baking them into the binary.
- **Model providers**: `[model_providers.*]` with `base_url` + `env_key` points
  at any OpenAI-compatible endpoint. `wire_api = "responses" | "chat"`.
- **MCP servers**: `[mcp_servers.*]` — custom tools without touching Rust.
- **Hooks**: `[hooks]` (PreToolUse, PostToolUse, SessionStart, UserPromptSubmit,
  Stop, ...) run arbitrary commands — personal automation goldmine.
- **Skills**: SKILL.md files in `~/.codex/skills/` or project `.codex/skills/`.
- **Feature flags**: large `[features]` set (multi_agent, web_search,
  browser_use, code-mode JS runtime, memories, ...). Many dormant behaviors are
  a flag flip away. Schema: `codex-rs/core/config.schema.json`.
- **Profiles**: `[profiles.*]` for per-context settings; project-level overrides
  via `.codex/config.toml` in a repo.

### Tier 1 — code changes in low-churn, high-leverage spots

| What | Where | Notes |
|---|---|---|
| Default system prompt | `codex-rs/protocol/src/prompts/base_instructions/default.md` | 275-line markdown, `include_str!`'d. Highest leverage file in the repo. |
| Model-specific prompts | `codex-rs/core/templates/model_instructions/` | Per-model templates with `{personality}` placeholder. |
| Personalities | `codex-rs/core/templates/personalities/` | Add new variants. |
| Custom context fragments | new module in `codex-rs/core/src/context/` implementing `ContextualUserFragment` (trait in `codex-rs/context-fragments/`) | Standing knowledge injected into every turn (preferences, host inventory, etc.). Keep each fragment bounded (<10K tokens; >1K needs care per upstream review rules). |
| New built-in tool | new handler in `codex-rs/core/src/tools/handlers/` implementing `ToolExecutor` (+ `CoreToolRuntime`), registered in `tools/spec_plan.rs`, optional flag in `codex-rs/features/` | The `spec_plan.rs` registration is a one-liner in a churny file; keep the handler itself in its own new file. |
| New crate | `codex-rs/<my-crate>/` | Upstream's own guidance: resist adding to codex-core; new concepts get new crates. Also zero conflict risk. |

### Tier 2 — edits to high-churn upstream files (avoid; last resort)

These attract constant upstream changes and will conflict on nearly every rebase:

- `core/src/session/mod.rs`, `core/src/session/turn.rs`, `core/src/codex.rs`
- `core/src/tools/spec_plan.rs` (beyond one-line registrations)
- `tui/src/app.rs`, `tui/src/chatwidget.rs`, `tui/src/bottom_pane/*`
- `protocol/src/protocol.rs` (Op/EventMsg enums)
- anything in `app-server-protocol/` (breaking-change surface for all clients)

If a customization truly requires these, keep the edit to a minimal hook that
calls out to a new module owned by us.

---

## 4. Nix integration

The repo already ships a flake (`flake.nix`) exposing:

- `packages.<system>.codex-rs` (also `default`) — builds the `codex` binary via
  `codex-rs/default.nix` for `{x86_64,aarch64}-{linux,darwin}`
- `devShells.<system>.default` — rust toolchain + clang/openssl/cmake dev shell

### Consuming from my personal flake

```nix
{
  inputs.codex.url = "github:quinnovator/codex/personal";

  # then per-host:
  environment.systemPackages = [ inputs.codex.packages.${pkgs.system}.default ];
  # or home-manager: home.packages = [ ... ];
}
```

Update with `nix flake update codex` (or `nix flake lock --update-input codex`).
Pinning to the `personal` branch means hosts get customizations after each
rebase + push; the lockfile makes rollout deliberate per `nix flake update`.

### Per-host notes

| Host | Delivery |
|---|---|
| macOS (darwin) | flake package (`aarch64-darwin`/`x86_64-darwin`). Sandbox = Seatbelt. |
| NixOS | flake package. Sandbox = Landlock (bwrap fallback behind feature flag). |
| Ubuntu | Nix (single-user or daemon) + same flake package. |
| Windows | **No native Nix.** Options: (a) WSL2 + Nix, consuming the Linux flake package; (b) native `cargo build --release -p codex-cli` (upstream supports Windows; see `.github/workflows/rust-release-windows.yml`); (c) add a fork release workflow that cross-builds a Windows binary and install it via my Windows provisioning. Prefer (a) for consistency. |

### Nix maintenance gotchas

- `codex-rs/default.nix` uses `cargoLock.lockFile` + `cargoLock.outputHashes`
  for git dependencies. After a rebase, if upstream added/changed a **git**
  dependency in `Cargo.lock`, the Nix build will fail with a hash mismatch —
  add/update the entry in `outputHashes`.
- `doCheck = false` — Nix builds don't run tests; run `just test` locally
  before pushing (see below).
- Config (`~/.codex/config.toml`, skills, AGENTS.md) should be provisioned by
  home-manager alongside the package so all hosts behave identically. Keep
  secrets (API keys) out of the flake; use `env_key` referencing variables
  provided by my secrets management.

---

## 5. Development workflow

All Rust work happens in `codex-rs/` and follows upstream's `AGENTS.md`
(authoritative — read it). Quick reference:

```bash
cd codex-rs
just fmt                      # after any code change
just fix -p <crate>           # clippy autofix, scoped
just test -p <crate>          # test the crate you touched (never raw cargo test)
just test                     # full suite only if common/core/protocol changed
cargo insta pending-snapshots -p codex-tui   # after TUI-visible changes
```

- Nix dev shell: `nix develop` at repo root for a pinned toolchain.
- Prompt/markdown-only changes still need a rebuild (`include_str!`), but no
  snapshot updates unless TUI rendering changed.
- If `Cargo.toml`/`Cargo.lock` change: `just bazel-lock-update` from repo root
  (upstream CI checks lockfile drift; keeps rebases clean even though we don't
  run their CI).

---

## 6. Fork features

Customizations added on `personal` (kept small and behind config so upstream
rebases stay cheap):

### Bifrost gateway integration

Codex is natively compatible with the local Bifrost gateway
(`modules/home/common/ai/bifrost.nix` in my nix-flakes repo):

1. **Built-in `bifrost` provider** (`model-provider-info`): points at
   `http://127.0.0.1:8318/openai/v1` (override with `BIFROST_BASE_URL`),
   auths via `BIFROST_API_KEY`, Responses wire API, no websockets. Selecting
   `model_provider = "bifrost"` works with zero provider config on any host.
2. **Additive model catalog** — `model_catalog_extra_json` config key
   (`config` + `core` crates, `ExtendedModelsManager` in `models-manager`):
   unlike `model_catalog_json` (which replaces the catalog and disables
   remote refresh), the extra catalog is *merged* into the bundled/remote
   catalog — extra entries win on slug conflicts. Point it at a generated
   JSON of the Bifrost alias models; no more `codex debug models --bundled`
   + jq merge machinery in home-manager.
3. **Per-model provider binding** — catalog `ModelInfo` entries accept an
   optional `"model_provider": "<provider-id>"`. Selecting such a model
   (config default, `/model` picker, or thread-settings switch) routes that
   turn's requests through the bound provider; other models keep the session
   provider. Implemented via turn-time provider resolution
   (`core/src/session/turn_context.rs::effective_provider_for_model`) and a
   provider-scoped model client swap in `run_turn`
   (`ModelClient::for_provider`). Unknown provider ids fall back to the
   session provider with a warning. Integration test:
   `core/tests/suite/model_provider_binding.rs`.

Together these replace the per-model shell wrappers (`codex-glm`,
`codex-kimi`, ...) and profile configs: one `codex` command, switch between
`gpt-*` and Bifrost models mid-session in the picker. Per-model behavior
(e.g. no-vision instructions for GLM/Qwen) can be embedded in each catalog
entry's `base_instructions`.

### Consensus quorum (ported from Pi's plan-mode quorum)

One question fanned out to N stance-specialized, read-only member sub-agents
(one per configured model), then a synthesizer red-teams every answer and
merges them into a single verdict with disagreements + confidence. Ported
from `pi-harness` (`solicitPlans.ts`/`synthesize.ts` in my nix-flakes repo).

Config (`[consensus]` in `config.toml`; requires the multi-agent runtime):

```toml
[consensus]
enabled = true
models = ["gpt-5.5", "kimi-latest", "gemma-4-31b"]  # catalog slugs; per-model provider bindings apply
synthesizer_model = "gpt-5.5"                        # optional; defaults to the session model
timeout_ms = 600000                                  # per phase (quorum, synthesis)
```

Pieces:

1. **`codex-consensus` crate** — stances (architecture-first,
   standards-and-safety-first, delivery-first, test-and-observability-first),
   member/synthesizer prompt templates, lenient `CONFIDENCE:` parsing, caps.
2. **`consensus` tool** (`core/src/tools/handlers/consensus.rs`, spec in
   `consensus_spec.rs`, registered in `spec_plan.rs` when enabled): spawns
   members via `AgentControl` with `SubAgentSource::Other("consensus:*")`
   (no completion-notification spam), read-only sandbox + `AskForApproval::
   Never`, recursive consensus disabled in member configs. Partial member
   failure is tolerated; if synthesis fails the raw member answers are
   returned so the caller can merge itself. Members show up in the `/agent`
   status feed while racing.
3. **Protocol events** `ConsensusQuorumBegin/End` → app-server
   `ThreadItem::ConsensusToolCall` (event_mapping, thread_history, rollout
   persistence of the end event) → TUI cells in `tui/src/consensus.rs`
   (racing roster, ✓/✗ scoreboard, verdict preview, confidence).
4. **`/consensus <question>`** TUI slash command — submits a turn instructing
   the agent to call the tool with the question verbatim.

Tests: `core/tests/suite/consensus.rs` (integration: full quorum + partial
failure), `consensus/src/lib_tests.rs`, `tui/src/consensus_tests.rs`
(snapshot: `consensus_transcript`).

## 7. Intended personal usage

- **One agent, every host**: same binary + same provisioned `~/.codex` config on
  darwin/NixOS/Ubuntu (via flake) and Windows (via WSL2), so muscle memory and
  behavior are identical everywhere.
- **Prompt-first personalization**: my voice/conventions live in the base
  instructions override (config first; promoted into
  `protocol/src/prompts/base_instructions/default.md` once stable).
- **Personal context fragment** (planned): a `ContextualUserFragment` injecting
  standing personal context (host info, preferences) into every session.
- **Personal tools**: MCP servers for my own services first; promoted to
  built-in handlers only if latency/coupling justifies it.
- **Hooks for observability**: notify/hook commands wired into my own
  notification stack.

### Roadmap / ideas

- [x] Native Bifrost gateway support (built-in provider, additive catalog,
      per-model provider binding — see "Fork features")
- [x] Consensus quorum tool + `/consensus` TUI command (see "Fork features")
- [ ] Wire `[consensus]` models from nix-flakes `model-aliases.nix`
- [ ] Simplify nix-flakes `codex.nix`: drop catalog-merge activation script,
      profile wrappers, and `local_ai_gateway` provider config
- [ ] Home-manager module for `~/.codex/config.toml` + skills, shared across hosts
- [ ] Custom base instructions (config-level, then promote to `default.md`)
- [ ] Personal `ContextualUserFragment` (new module in `core/src/context/`)
- [ ] Windows delivery decision (WSL2 vs fork release workflow)
- [ ] Evaluate `[features]` flags worth enabling (code-mode, memories, web_search)
- [ ] Trim unused surfaces from the build if binary size/build time bothers me
