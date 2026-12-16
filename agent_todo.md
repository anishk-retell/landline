# Landline
- Agents should not modify this file other than to put (FINISHED) next to finished points. 

## Features
- Supports the following providers
    - OpenAI (API key or subscription)
    - Claude (API key or subscription) 
- Reads existing system, user, and project level AGENTS.md & CLAUDE.md files (dedupes them if they have the same text). 
- Handles skillbooks the same way codex and claude code do. 
- Automatic parallel compaction: (prompt driven, prompts the agent to generate a summary of the current session). 
- Session resumption (via --resume for sessions within the cwd or --resume-all to see all sessions) 
- Automatic session cleanup after 90 days of inactivcity. 
- Tools
    - Terminal (2 tools really, start shell and submit command) 
    - Read file 
    - Write file 
    - Get Session Workspace (just creates a directory in ~/.landline/session_workspaces/ that the agent can use for session-wide scripts, docs, memories, etc/. This directory should be cleaned up along with sessions).
    - Get Role Workspace (creates and returns ~/.landline/role_workspaces/) (FINISHED)
    - Get Global Workspace (creates and reutrns ~/.landline/global_workspace/ this workspace is shared by all sessions and persists forever. It can be used for persistant tools, memories, etc). 
- A config 'keep computer active while agent running' (false by default) 
- Display Name. This should just be provider and model name. The role name (if role is set) should also be included before provider and model name. (FINISHED)
- A '/' command system like many other harnesses have. (FINISHED)
    - `/provider` (does what you'd expect, allows user to signin with a provider) (FINISHED)
    - `/model` (model, reasoning effort selector and optionally role selector) (FINISHED)
    - `/compact [sync|async]` (runs a compaction. Sync by default) (FINISHED)
    - `/role` (allows viewing and creating roles. Creation should just involve setting a name. users can edit `SOUL.md` directly). (FINISHED)
- Role (FINISHED)
    - Roles should have their data in `~/.landline/<role-name-normalized>/` (FINISHED)
    - Each role should have a `SOUL.md` file auto populated with the role's name (non-normalized) (FINISHED)
    - Whenever a role is added to a session (either GC, or selected from the model selector in a normal session), it should automatically load the `SOUL.md` file. (FINISHED)
    - Also maintain a `role_config.toml` file. This should just contain the non-normalized name for now. (FINISHED)
    - An agent can only have 0 or 1 role (in normal or GC context). (FINISHED)
- Group Chat Mode (FINISHED)
    - This is a seperate chat type (the current one can be of type 'normal') (FINISHED)
    - You can create a chat of this type by running `ll gc` (FINISHED)
    - When you're dropped in, you will be the only person in the GC (no agents yet) (FINISHED)
    - You can add agents via the `/add_participant` command (only available in GC). This will allow you to select a model & reasoning level as well as optionally a role and optionally a name (if a name is not chosen, it should automatically select some name from a hardcoded list, feel free to make these names created/funny). (FINISHED)
    - Whenever you send a message, it triggers an agent turn only if you include `@<agent-name>`. Whenever I type `@` a pop up (similar to that for slash commands) should apear and give me a list of all the existing agents in the chat.  (FINISHED)
    - All messages and tool calls should be saved to the session history. However, for any given agent, they should only see their own tool calls (but all messages by the human user and all agents). (FINISHED)
    - An agent message should also trigger a turn for another agent by placing `@<agent-name>` in their output (FINISHED)
    - If a message (from user or agent) has multiple `@<agent-name>` in it, it should trigger a turn for all agents listed. (if the same agent is mentioned multiple times, it should still only trigger a single turn). (FINISHED)
    - User (and agent) messages that don't mention anyone should get displayed in the TUI as normal and added to the session history, but not trigger any agent turn. (though later agent turns should be ablet to see this message just like any other message). (FINISHED)
    - Mentioning an agent just triggers a turn. If you have specific instructions for that agent, you should probably put them in the same message as the mention. (FINISHED)
    - Make this all of this `@` behavior is documented in the prompt for GC. (FINISHED)
    - part of the prompt: "an agent may delegate something to another agent in the chat if it makes sense to do so". (FINISHED)


## Architecture
- All prompts (except for tool descriptions) should go in src/prompts.rs
- All tools should go in src/tools/<tool-name>.rs and each tool should gets it own file (terminal should have 3, one for each tool and one lib.rs, read file should have 2, one for read file and another for lib.rs). 
- This should be a TUI only for now. Use ratatui. The TUI should be vsually appealing.  
- Config should be stored in ~/.landline/config.toml (every config option should have a default, and it should pre-polulate this file with all the defaults, using comments to describe each option). 
- This tool should be fairly fast. 

## Roadmap
- Permissions system. For now, everything is allowed. 
