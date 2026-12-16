# Landline
- This is a agent harness created by Retell. 
- It's largely tailored towards software development. 


## Getting started

Build with a current stable Rust toolchain on macOS or Linux.

```sh
cargo build --release --locked
./target/release/ll
```

To use `ll` from other projects, run `cargo install --path . --locked` and start
it in the directory you want the agent to work in. **Use trusted projects and
skills.** Shell commands, file writes, and skill commands run with your access
and without confirmation.

Landline creates [a commented config](src/defaults.toml) at
`~/.landline/config.toml` on first launch. Missing settings use the defaults.
The default provider is OpenAI. With `auth = "auto"`, an environment key takes
priority over the provider's signed-in CLI. You can override these choices per
launch with `--provider`, `--auth` and `--model`.

| Provider | API key in your environment | Subscription setup |
| --- | --- | --- |
| `openai` | `OPENAI_API_KEY` | Sign in with ChatGPT using [`codex login`](https://developers.openai.com/codex/auth/) |
| `claude` | `ANTHROPIC_API_KEY` | Sign in with [`claude auth login`](https://code.claude.com/docs/en/authentication) |

```sh
ll --provider claude --auth subscription
ll --provider openai --auth api-key
ll --resume
ll --resume-all
```

API keys use the provider APIs directly. Subscription mode needs a current
provider CLI on your path. It uses the CLI's own authentication and exposes
Landline's tools over a private local MCP connection.

### Working in the TUI

| Control | Action |
| --- | --- |
| Enter · Ctrl+J | Send a message · insert a newline |
| ↑ / ↓ · PgUp / PgDn | Recall messages · scroll the transcript |
| Ctrl+T | Toggle full tool arguments and results |
| F1 · F2 | Open help · search skills |
| `/` · Tab | Browse commands and skills · complete the highlighted item |
| Esc · Ctrl+D | Interrupt a turn · quit |

Tool calls appear between the messages that precede and follow them. For
`shell_command`, the compact view shows up to two rows of the command. A
`↵` marks a line break and `…` marks a shortened preview. Press Ctrl+T to see
the original script, shell ID and output.

### Slash commands

Type `/` at the start of a message and keep typing to filter the menu. Use
↑ and ↓ to select, Enter to choose, and Esc to close or go back.

| Command | Action |
| --- | --- |
| `/provider` | Connect OpenAI or Claude with a subscription or API key. Signing in leaves the active model and provider unchanged. |
| `/model` | Browse OpenAI and Claude models together. Choose a model, reasoning effort and optional role. |
| `/role` | Browse roles, preview their instructions or create a role by name. |
| `/compact` or `/compact sync` | Summarize the conversation and wait before sending another message. You can still draft a message or press Esc to cancel. |
| `/compact async` | Summarize in the background while you continue chatting. Messages added during compaction are kept. |
| `/context` · `/skills` | List instruction files or browse installed skills. |
| `/help` · `/quit` | Show shortcuts or exit Landline. |

On a subscription row, Enter uses the current CLI account or starts sign-in.
Press L to sign in again. On an API-key row, paste the key into the masked
field or press Enter to reuse an available key. Landline checks access to the
provider's model list and keeps newly entered keys in memory for this run.
Subscription credentials are managed by the provider CLI.

The model picker labels each entry with its provider and connection method.
Use **Other model…** under the appropriate provider for a custom ID. If both
sign-in methods are available, press ← or → on the reasoning effort screen
to choose between them. Esc goes back without applying the selection.

For example, `/provider claude subscription` connects Claude while keeping
your current model. Use `/model claude-sonnet-5-5 high` to switch to Claude
or `/model gpt-5.4 medium` to switch back to OpenAI. The next request shares
the active conversation context with the chosen provider.

### Remembered models

New sessions use the last model for the provider selected by `--provider`
or `config.toml`. An explicit `--model` takes precedence. If there's no usable
saved choice, Landline uses `openai_model` or `claude_model` from the config.
Resumed sessions keep the existing launch behavior and use the config or
`--model`. Choosing **New** in the resume picker uses the remembered model.

Confirming a model with `/model` or sending a message saves that provider's
model in `~/.landline/state.sqlite3`. Connecting an account with `/provider`
leaves the choice unchanged. The database contains only model IDs, one per
provider. Set `openai_reasoning_effort` and `claude_reasoning_effort` in
`config.toml` for persistent effort preferences. If the remembered model
doesn't support the configured effort, Landline uses `default`.

### Roles

Open `/role` and choose **Create role…**, or type `/role create Code Reviewer`.
Landline creates `~/.landline/code-reviewer/` with two files. `role_config.toml`
stores just the original name. `SOUL.md` starts with that name as a heading.
Edit `SOUL.md` directly to describe how the role should work. In `/role`,
select a name and press Enter to view the file and its location.

Directory names use lowercase letters and numbers with hyphens between words.
Names that map to the same directory cannot overwrite an existing role.

Creating or viewing a role leaves the active conversation unchanged. To use
one, open `/model`, choose a model and effort, then select a role or **No role**.
Esc goes back without applying changes. If no roles exist, confirming effort
finishes the selection. Direct commands like `/model gpt-5.4 high` keep the
current role.

Each session remembers its role. Landline loads `SOUL.md` when you select the
role, resume the session or send a new message. Changes take effect on the
next turn. Replies keep the name they were sent under, for example
**Code Reviewer · OpenAI · gpt-5.4**.

The `get_role_workspace` tool creates a persistent directory for the active
role, such as `~/.landline/role_workspaces/code-reviewer/`. Sessions using
the same role share this directory. Session cleanup leaves it in place.

### Skills and sessions

Landline reads system and home instructions, then project instructions from
the repository root down to the session directory. Use `/skills` to see
discovered `SKILL.md` files from `.agents/skills`, `.codex/skills`,
`.claude/skills`, and `.landline/skills`. Invoke a skill with `$name` or
`/name arguments`. The model can load relevant skills on demand. Skill
commands run at invocation time. All skills load into the current
conversation, even when their frontmatter specifies `context: fork`.

The first message starts a local transcript under `~/.landline/sessions/`.
Transcripts include tool arguments and output and can contain sensitive data.
The `decline_to_respond` tool ends a turn silently. Landline keeps the user's
message and any completed work, and omits the decline from the transcript
and future model requests.
Background compaction summarizes older messages and keeps the transcript
available for scrolling. Resuming restores the original project directory
and session workspace. Shell processes last only until exit. On startup,
Landline removes inactive sessions and their workspaces after 90 days.
The global workspace persists.

Set `keep_computer_active_while_agent_running = true` to prevent idle system
sleep during a turn or background summary. This uses `caffeinate` on macOS or
`systemd-inhibit` on Linux and leaves display sleep unchanged.

