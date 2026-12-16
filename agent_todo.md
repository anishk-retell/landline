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
- Spaning subagents. 
- Tools
    - Terminal (2 tools really, start shell and submit command) 
    - Read file 
    - Write file 
    - Get Session Workspace (just creates a directory in ~/.landline/session_workspaces/ that the agent can use for session-wide scripts, docs, memories, etc/. This directory should be cleaned up along with sessions).
    - Get Global Workspace (creates and reutrns ~/.landline/global_workspace/ this workspace is shared by all sessions and persists forever. It can be used for persistant tools, memories, etc). 
- A config 'keep computer active while agent running' (false by default) 
- A '/' command system like many other harnesses have. (FINISHED)
    - `/provider` (does what you'd expect, allows user to signin with a provider) (FINISHED)
    - `/model` (model & reasoning effort selector) (FINISHED)
    - `/compact [sync|async]` (runs a compaction. Sync by default) (FINISHED)

## Architecture
- All prompts (except for tool descriptions) should go in src/prompts.rs
- All tools should go in src/tools/<tool-name>.rs and each tool should gets it own file (terminal should have 3, one for each tool and one lib.rs, read file should have 2, one for read file and another for lib.rs). 
- This should be a TUI only for now. Use ratatui. The TUI should be vsually appealing.  
- Config should be stored in ~/.landline/config.toml (every config option should have a default, and it should pre-polulate this file with all the defaults, using comments to describe each option). 
- This tool should be fairly fast. 

## Roadmap
- Permissions system. For now, everything is allowed. 
- Group Chat Mode
    - This is a seperate chat type (the current one can be of type 'normal')