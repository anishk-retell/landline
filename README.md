# Landline
- This is a agent harness created by Retell. 
- It's largely tailored towards software development. 


## Getting started

Build with a current stable Rust toolchain on macOS or Linux.

```sh
cargo build --release --locked
./target/release/lln
```

To use `lln` from other projects, run `cargo install --path . --locked` and start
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
lln --provider claude --auth subscription
lln --provider openai --auth api-key
lln gc
lln gc --resume
lln --resume
lln --resume-all
```

API keys use the provider APIs directly. Subscription mode needs a current
provider CLI on your path. It uses the CLI's own authentication and exposes
Landline's tools over a private local MCP connection.

### Working in the TUI

| Control | Action |
| --- | --- |
| Enter · Shift+Enter | Send a message · insert a newline |
| Mouse wheel or trackpad | Scroll the transcript without changing the draft |
| ↑ / ↓ | Move between draft lines or recall prompts |
| Ctrl+T | Toggle full tool arguments and results |
| F1 | Open help. Scroll with ↑ / ↓ or PgUp / PgDn and close with F1 or Ctrl+G. |
| F2 | Search skills |
| F3 · `@` in a group | View members or invite an agent · complete a mention |
| F4 | Focus the agents sidebar · open it on narrow terminals |
| `/` · Tab | Browse commands · complete the highlighted item |
| Click a subagent · Esc | Open its read-only chat · return to the main chat |
| Ctrl+G | Close a menu or go back |
| Ctrl+C | Stop the current response |
| Ctrl+D | Quit Landline |

If your terminal sends Shift+Enter as plain Enter, use Alt+Enter for a newline.

Each agent's response shows its latest four lines of tool activity, including
background results. As calls arrive, older lines roll out of view. An `…` in
the left margin marks hidden lines. Press Ctrl+T to see all calls in arrival
order with their full arguments and output. Press it again to collapse them.

In compact view, `shell_command` previews use up to two lines of the command.
A `↵` marks a line break and a trailing `…` marks a shortened command.

### Background tools

Most tools wait for a result by default. An agent can pass `"async": true`
to those tools to get a task ID immediately and keep working. For example,
this call runs a build in an existing shell.

```json
{"shell_id": "example", "command": "cargo build", "async": true}
```

Each agent can run up to 64 background tools at once. An extra call returns
an error immediately. Use separate shell IDs for concurrent commands.
A task ID confirms the request was accepted. A matching result shows
whether it succeeded. Press Ctrl+T for full arguments and output.

A completed task starts a follow-up turn for its owner, including on failure.
If the agent is busy, all results waiting when it becomes available arrive
in one turn. In groups, the first result reserves a place alongside queued
mentions. Other agents cannot see the output or receive mentions from it.
The agent can call `decline_to_respond` alone to wait silently. This turn
control always runs immediately.

You can send a new message while only background work is running. In a solo
chat, follow-ups use the model and role selected when the follow-up starts.
Ctrl+C stops the response. Running shell commands, background jobs and their
pending follow-ups continue. There is no shortcut to cancel them.
Quitting stops the jobs.
Resuming restores the transcript without restarting jobs or replaying follow-ups.

### Private subagents

In solo and group chats, an agent can use `spawn_subagent` to delegate an
assignment. The tool takes the same model, provider, reasoning effort, role
and name options as `add_participant`, plus a required `prompt`. For example,

```json
{"model":"gpt-5.4","reasoning_effort":"high","name":"Nova","prompt":"Review the current diff for data loss risks. Do not edit files."}
```

The subagent starts immediately as a background task. It gets the project
instructions, its chosen role and the assignment. It has fresh context,
separate shells and its own tools. It shares files and the session workspace.
It cannot spawn another agent, join the group or trigger mentions.

The parent gets a private follow-up when the subagent finishes an assignment.
The subagent then waits for more messages with its context and shells intact.
Each live subagent holds one of the parent’s 64 background slots, even while
idle. Only the parent can use the task ID from `spawn_subagent` to manage it.

| Tool | Arguments | Behavior |
| --- | --- | --- |
| `send_subagent` | `task_id`, `message` | Wake an idle child or queue a turn after its current response. Messages are handled in order. |
| `read_subagent` | `task_id`, optional `cursor` | Return status, committed replies and `next_cursor` immediately. Pass that cursor next time to skip earlier replies. Reading preserves automatic follow-ups. |
| `kill_subagent` | `task_id` | Stop the child, its shells and its background work. Discard queued messages. Completed side effects remain. |

The main transcript shows the spawn call. Click a subagent in the **Agents**
sidebar to read the original assignment, later messages and committed replies.
Scroll with the wheel, ↑ / ↓ or PgUp / PgDn. The view is read-only. Press
**Esc** to return to the main chat with your draft and scroll position intact.
Esc has no other action. The session journal saves these messages for
resumption. Child tool calls and their results stay out of both views and
the journal. Resuming never restarts a subagent.

The **Agents** sidebar lists each agent’s open shells, pending async tools
and subagents. A filled dot indicates activity. An open circle marks an idle
subagent. A saved conversation shows ✓ on success, × on failure and – on
cancellation. Click an agent name to collapse or expand
its list. Scroll over the sidebar to browse it independently of chat.
Press **F4** to focus the list, ↑ or ↓ to select an agent, Enter to toggle
it and F4 to return to the draft. PgUp and PgDn scroll long lists.

### Group chats

Start a group with `lln gc`. You begin alone and can post notes immediately.
Use `/provider` to connect accounts, then `/add_participant` to choose a
model, reasoning effort, optional role and name. Landline suggests an unused
name at random. Press Enter to accept it, or type your own. Names start with
a letter or digit and can contain letters, digits, underscores and hyphens,
up to 24 characters.
Each name identifies one participant for the life of the group.

Agents can invite teammates with the group-only `add_participant` tool.
For example, you can ask Pip to invite a reviewer.

> @Pip invite Nova with gpt-5.4, high effort and the Code Reviewer role.
> Ask Nova to review the diff.

The agent chooses a `model` and can set `reasoning_effort`, an existing
`role` and a `name`. By default, Landline uses the model's default effort,
assigns no role and picks an unused name at random. It uses a connected account and
infers the provider from the model ID. The agent can specify `provider`
for a custom model ID or `default`. A new member joins immediately and
waits for a fresh @mention before taking a turn.

Press **F3** to see the roster. Enter inserts the selected name into the
draft and **A** invites another agent. Typing **@** anywhere in a message
opens the mention menu. Use ↑ and ↓ to choose, Tab to complete, or Ctrl+G to
close. Enter on an exact handle at the end of the draft sends the message.
In the middle of a draft it completes the name and keeps you in the editor.
The composer shows who will reply, or **Post only** when nobody will.

| Message | What happens |
| --- | --- |
| `We need a migration plan.` | Everyone can read the note later. Nobody takes a turn. |
| `@Pip draft the plan. @Mochi check the risks.` | Pip and Mochi work in parallel. Either can reply first. |
| `@Pip check the index, then @pip check the query.` | Pip takes one turn for the whole message. |

Matching ignores case. Include instructions alongside each mention. Agents
can delegate with the same syntax. A message requests one turn per distinct
recipient. If an agent is busy, it handles later requests in arrival order
while other agents keep working. For a review that depends on a draft,
ask Pip to mention Mochi when the draft is ready.

An agent can call `wait_for_agent` with `{"name": "Pip"}` to get a private
follow-up when Pip's current turn ends. If Pip is waiting to start, the
wait covers the first queued turn. Later turns and background jobs
don't extend the wait. This group-only tool always runs in the background.
Even if Pip is already idle, the caller gets a task ID and the result is
ready immediately. An unknown name fails before launch. Waiting never
requests a turn from Pip.

Self-mentions, unknown names, email addresses and handles in tool output
do not request turns. Use a plain name or escape the at sign as `\@Pip` when referring to
someone without inviting a reply.

You can keep posting while agents work. F3 shows each agent's activity and
queued requests. Press Ctrl+C to stop active responses and clear queued
mentions. Background work and its follow-ups continue.

The saved history includes everyone's completed messages and tool results
in arrival order. In compact view, agents working at the same time each have
their own four-line tool preview. Each agent receives the shared messages,
its own tool history, and its own summary.
Shell handles are separate. Participants share the project files and
session workspace. Each role has its own `SOUL.md` and can use its role workspace.
Manual `/compact` can make one summary request per participant. Automatic
compaction runs for the agent taking a turn.

Groups are marked **GC** in the resume picker. Use `lln gc --resume` or
`lln gc --resume-all` to list groups only. Membership is saved as soon as
you add someone. Resuming restores the roster and transcript without
replaying old mentions. Reconnect missing accounts through `/provider`.

### Slash commands

Type `/` at the start of a message and keep typing to filter the menu. Use
↑ and ↓ to select, Enter to choose, and Ctrl+G to close or go back.
Choose `/skills` or press F2 to search installed skills and insert one into your draft.

| Command | Action |
| --- | --- |
| `/provider` | Connect OpenAI or Claude with a subscription or API key. Signing in leaves the active model and provider unchanged. |
| `/model` | In a normal chat, choose a model, reasoning effort and optional role across providers. |
| `/add_participant` | In a group chat, choose an agent's model, effort, optional role and name. |
| `/role` | Browse roles, preview their instructions or create a role by name. |
| `/rename <name>` | Set the session title shown in the resume picker. A name is required and can contain spaces. |
| `/compact` or `/compact sync` | Summarize the conversation and wait before sending another message. You can still draft a message. |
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
to choose between them. Ctrl+G goes back without applying the selection.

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
Landline creates `~/.landline/role/code-reviewer/` with two files. `role_config.toml`
stores just the original name. `SOUL.md` starts with that name as a heading.
Edit `SOUL.md` directly to describe how the role should work. In `/role`,
select a name and press Enter to view the file and its location.

Directory names use lowercase letters and numbers with hyphens between words.
Names that map to the same directory cannot overwrite an existing role.

Creating or viewing a role leaves the active conversation unchanged. To use
one, open `/model`, choose a model and effort, then select a role or **No role**.
Ctrl+G goes back without applying changes. If no roles exist, confirming effort
finishes the selection. Direct commands like `/model gpt-5.4 high` keep the
current role.

A normal chat remembers its role. A group remembers a separate role for
each participant. Landline loads `SOUL.md` when you choose a role and reads
it again before that agent's next turn. Replies keep the name they were sent under, for example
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

The first message, group invitation or `/rename` starts a local transcript under
`~/.landline/sessions/`.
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
sleep during a turn, background tool or summary. This uses `caffeinate` on macOS or
`systemd-inhibit` on Linux and leaves display sleep unchanged.

