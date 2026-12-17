---
name: snag
description: "Report environment problems to the fleet's central issue log with the `snag` CLI. Use whenever you hit or work around a disk, missing tool, broken setup, missing data, network, auth or wrong-docs problem that is not part of the task itself, even if your workaround succeeded."
---

# snag: report what got in your way

Keep working around problems, but report each one once, so the user can fix the root
cause for every agent. Reporting takes one command and never fails or blocks: if the
server is down, the report is queued and sent later.

Report when time was lost to the environment, not to the task: disk full, a tool or
dependency missing, setup or config broken, expected data or files missing, network or
auth failures, docs or instructions that turned out wrong. Don't report bugs in the code
you were asked to change, or your own mistakes.

```sh
snag report "<short, stable title>" -k <disk|tool|setup|data|network|auth|docs|other> \
  -d "<what failed: command and key error line>" -w "<what you did instead>"
```

- Title: name the problem, not this occurrence ("uv not on PATH in Codex shells", not
  "uv failed at 14:02"). Same title and kind = same issue; repeats are counted.
- Host, agent, thread, directory and repo are added automatically.
- Never put secrets in a report. Obvious tokens are masked, but don't rely on it.
- `snag log` shows recent reports and the device each came from (`--host <name>` to filter).
- `snag ls` lists open issues and `snag show <id>` shows one. Check them when you
  suspect a known problem; the workaround may already be there.
- Mark an issue fixed with `snag resolve <id> -m "<fix>"` only after you fixed the root
  cause yourself.
