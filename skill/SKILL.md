---
name: snag
description: "Use when anything outside your task blocks or slows you (disk, missing tool, broken setup, missing data, network, auth, wrong docs), even if you worked around it: run snag report, then continue."
---

# snag: report what got in your way

Keep working around problems, but report each one. One command; it never fails or
blocks (queued if the server is down). The server groups and analyses reports, so
don't search for duplicates first.

Report time lost to the environment, not to the task: disk full, missing tool or
dependency, broken setup or config, missing data or files, network or auth failures,
wrong docs or instructions. Not bugs in the code you were asked to change, or your own
mistakes.

```sh
snag report "<what is wrong>" -k <disk|tool|setup|data|network|auth|docs|other> \
  -d "<command and key error line>" -w "<what you did instead>"
```

- Host, agent, thread, directory and repo are added automatically.
- Never put secrets in a report.
