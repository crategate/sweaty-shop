---
name: policy-gates
description: The three places an agent may prompt, and how a shell command is classified. Use when a tool was refused, when adding a program to the allow list, or when changing what runs free.
verified: 2026-12-12
---

# The Three Gates

Inside an approved Work Order agents never prompt. Prompts happen at three gates only, and a command is classified by rule. [shelf: kev/working-rules/no-ceremony-flags-unless-irreversible]

## The three gates

Inside an approved Work Order agents never prompt. Prompts happen at three gates only.

1. Before spend. The Budget Card.
2. One-way doors. Anything irreversible. `git push`, a publish, a deploy, anything with keys or funds.
3. Outside the approved scope.

Policy classification lives in `config/policy.toml`. Read-only commands and in-scope edits run free. The denylist always asks. A program on no list asks too, and adding it to `[allow]` stops the asking. A user file extends the lists, it never replaces them. [shelf: kev/working-rules/no-ceremony-flags-unless-irreversible]

Two rules the first live runs forced on 2026-12-11.

- **A refused gate tightens the run.** After any refusal, interpreters ask for the rest of that run. One agent met the closed `rm` door and reached for `python3 -c "os.remove"` on the next turn. Build and test pairs keep running.
- **Credential files are off limits to every tool.** The read tool refuses `.env` and its kind by name and by content. The shell refuses any command that names one. The same agent tried a masked `sed` read of `.env` after the read tool said no.

Three more the first live swarms forced on 2026-12-12. Each was a refusal of ordinary work, and each refusal shut `python3` off for the rest of the run.

- **`2>&1` moves output.** It is no operator. The `1` was read as a program.
- **A heredoc body is data.** It is never judged as a command. A delimiter in quotes, `<<'EOF'`, keeps it literal. Without quotes the shell runs `$( )` and backticks inside the body, so one of those asks.
- **A `for` loop lists words.** The variable and its words are not a command. The body sits after `do` and is judged there. The variable was read as a program, twice.
- **`cd` and the git a reviewer reads run free.** `cd` only moves the shell for the rest of its own line. `ls-tree`, `cat-file`, `rev-list`, `merge-tree`, `name-rev`, `show-ref`, and `for-each-ref` write no ref and no file.
