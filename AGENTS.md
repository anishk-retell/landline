# Working on Landline

Landline is a Rust terminal agent. The executable is `lln`. Read `README.md` for user-facing behavior and `agent_todo.md` for the scope and roadmap. Only add `(FINISHED)` markers to completed items in the todo file.

Backward compatibility with older on-disk formats is optional. Skip migrations and legacy readers for saved sessions, configuration, roles, SQLite state, and other local data unless explicitly requested.

## Where changes belong

| Area | Owner | Responsibility |
| --- | --- | --- |
| Startup | `src/main.rs` | Parse flags, open or resume a session, build the environment, and restore the terminal on exit. |
| Child processes | `src/process.rs` | Launch every child through `process::spawn` so concurrent macOS launches cannot inherit another agent's pipes. Keep all I/O and waiting outside the launch lock. |
| Terminal | `src/ui/` | Handle keys, drafts, overlays, terminal handoff for sign-in, and rendering. Send user actions to the controller. |
| Session orchestration | `src/controller.rs` | Start and interrupt turns, run explicit skills, track partial replies, coordinate compaction, and apply model selections. |
| Group chats | `src/group.rs` and `src/controller/group.rs` | Keep participant metadata and mention parsing in `group.rs`. The controller owns the roster, live agents, pending requests and cancellation. Render group controls in `src/ui/group.rs`. |
| Agent | `src/agent.rs` | Run a turn, emit events, record messages, and manage the background summary task. |
| Session persistence | `src/session.rs` | Own the JSONL journal, history snapshots, summary boundaries, resumption, locking, and cleanup. |
| Cross-session state | `src/state.rs` | Own `~/.landline/state.sqlite3` and its single `kv` table with a unique text primary key and a text value. Store only `last_model_used_<provider>` for now. |
| Instructions and prompts | `src/context.rs`, `src/prompts.rs` | Use `context.rs` for instruction and skill discovery. Keep model-facing prompts in `prompts.rs`, except for tool descriptions. |

Keep Ratatui and Crossterm out of session and provider logic. Render each turn's partial reply independently. UI notices stay local. Only the agent and session layer decide what enters the journal or future model context.

## Providers and model selection

- `src/config.rs` and `src/defaults.toml` define saved preferences. Give each setting a commented default. Use defaults for omitted settings.
- `src/providers/auth.rs` owns connected accounts, credential checks and sign-in preferences. `/provider` connects accounts. It leaves the active provider, model and reasoning effort unchanged.
- `src/providers/models.rs` owns model choices and validation. For new sessions, prefer `--model`, then the provider’s remembered model, then its config default. The controller saves only the model ID when a selection is confirmed or a user turn begins. Keep credentials, roles and reasoning effort out of SQLite.
- `/model` lists all providers together. Apply a selection through the controller after confirmation. Running turns and summaries retain their original selection.
- Accept new API keys only through the masked field. Keep these keys out of prompts, transcripts, config, logs and child-process environments. Let the provider CLI manage subscription credentials.
- To add a provider, create `src/providers/<name>/`, add its `ProviderId` and backend mapping in `src/providers/mod.rs`, and supply its config defaults. Implement the model catalog and effort rules in `mod.rs`, authentication in `auth.rs`, API encoding and decoding in `api.rs`, and CLI flags and events in `subscription.rs`.
- Shared provider modules own HTTP streaming, the tool loop, subprocess lifetime and the local MCP bridge. Keep provider-specific wire formats inside the provider directory. Replay data belongs only to the current request loop.

## Group chats

- `lln gc` starts an empty group. Persist the chat kind and participant records in the session journal. Keep actual credentials, role contents, shell handles and the live queue out of participant metadata.
- Use the shared mention parser for completion, highlighting and scheduling. Only newly committed human and agent messages can enqueue turns. Deduplicate by handle within each message and ignore self-mentions. Run distinct participants concurrently. Each participant handles its own requests one at a time in arrival order. A busy participant or a pending sign-in check must never block other participants. Never schedule from tools, notices, interrupted partials, summaries or replayed history.
- The local transcript includes every speaker and tool in journal order. Append each message or tool result and publish its event under the same shared history lock. Never buffer a whole turn before publishing. Apply visibility checks in `History` for snapshots, context refreshes and compaction. A participant sees all public dialogue and only its own tools. Keep separate shell handles, summary jobs and saved summary boundaries for each participant. Label peer messages in the incoming context.
- `/add_participant` is group-only. Reuse the normal model, effort and role selectors, then confirm the name before registering the participant. Keep the model picker default separate from existing participants. Ctrl+C stops active responses and clears queued mentions. Shells, background tasks and pending follow-ups survive. Esc only returns from the read-only subagent chat.
- The `add_participant` tool is available only to group members. Filter both API and MCP discovery and dispatch through the same scoped tool list. Route invitations through the controller and the same registration path as the picker. Resolve credentials there, leave picker defaults unchanged and wait for a new mention before starting the invitee.

## Roles

- `src/roles.rs` owns normalized directory names, role discovery, creation, `role_config.toml`, loading `SOUL.md` and persistent per-role workspaces. Store role files in `~/.landline/role/<normalized-name>/` and workspaces in `~/.landline/role_workspaces/<normalized-name>/`. Preserve the original name for display. Keep role files and workspaces outside session cleanup.
- `/role` manages the catalog. The `/model` picker applies at most one role together with the model and effort. Validate the full selection and load its instructions before committing changes. Each running turn keeps its own role snapshot.
- Save the role identifier as session metadata and the display name on each assistant message. Only the active role's instructions belong in the system prompt. Keep role changes and display names out of model-facing history and compaction message counts.

## Tools and commands

- For a new tool, add `src/tools/<name>/lib.rs` and the action file alongside it. Define the name, schema, description and handler together. Declare the module and register its definition once in `TOOLS` in `src/tools/mod.rs`. Use `read_file` as an example. Related terminal tools share a directory.
- API and MCP calls enter `tools::execute`. Explicit skill invocations enter `tools::explicit`. Both use the same dispatcher, including shell snippets embedded in skills. Keep any future permission checks at this shared boundary. All skills load into the current conversation.
- Preserve the provider's order of assistant text and tool calls in `tools::Step`. For subscriptions, drain pending CLI text at each MCP call. The journal and live transcript use the same order. Keep command previews separate from the original arguments.
- Turn-ending tools use `Action::Finish`. Inspect the whole batch before executing sibling calls or recording assistant text. A decline leaves the user message and completed work intact and adds no decline record or follow-up request.
- For a slash command, add a file under `src/ui/commands/`. Define its `COMMAND`, aliases, argument syntax, completions and handler there. Declare the module and add the command to `COMMANDS` in `mod.rs`. Help, completion and dispatch share that list. Built-ins stay local. A skill with a conflicting name remains accessible through `$name`.

## Session invariants

Compaction summarizes a snapshot and keeps the transcript available for scrolling. Only a successful, current summary may advance the saved boundary. Preserve messages that arrived while it ran. Manual compaction defaults to synchronous. Automatic and asynchronous summaries allow further turns.

## Verification and documentation

Use `cargo fmt --all -- --check`, `cargo check --locked --bin lln` and `cargo clippy --locked --bin lln -- -D warnings` for static checks. Run tests only when the user requests them.

`CLAUDE.md` and `AGENTS.md` are hard links in this workspace. Edit in place and verify with `ls -li CLAUDE.md AGENTS.md`. Both names should show the same inode. Git stores their contents independently, so check the link after a fresh checkout or an editor save that replaces a file.
