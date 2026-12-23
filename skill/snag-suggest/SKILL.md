---
name: snag-suggest
description: "Use when your work shows you something worth improving in the project but outside your task (a real bug, slow step, missing test, risky or confusing code), instead of opening a GitHub issue or only mentioning it: run snag suggest, then continue."
---

# snag suggest: record an improvement you came across

Stay on your task, but record the idea. One command; it never fails or blocks (queued if
the server is down). The user reads and judges suggestions on their own board, so don't
open a GitHub issue. Repeats are counted on the first one, so don't search for duplicates.

Suggest what you met while working and can point to: a concrete change, why it helps, and
where. Not style preferences, ideas you had to go looking for, or a bug your task covers
or your change caused: fix that one.

```sh
snag suggest "<the change, in one line>" -d "<why it helps, and where in the code>"
```

- Run it from inside the repository the idea is about.
- Host, agent, thread, directory and repo are added automatically.
- Don't build the idea, and don't accept or decline suggestions unless the user asks.
- Something broken in the environment (disk, tools, setup, network, auth, docs) is a
  `snag report`, not a suggestion.
- Never put secrets in a suggestion.
