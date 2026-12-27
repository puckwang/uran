# Quick start

English | [台灣中文](quickstart.md)

This guide goes from an installed binary to one chat coordinating several threads. Day-to-day work happens in the WebUI. To install uran, see [Installation](installation.md).

The WebUI and the linked documents are in Traditional Chinese. Labels below are shown as they appear on screen, with the English in parentheses.

## 1. Open the WebUI

This is the only step that needs a terminal:

```sh
uran web passwd                          # set the WebUI password; the user is uran
uran config set web.enabled true --yes
uran start                               # builds all images on first run (a few minutes)
uran web trust                           # prints the command that trusts the local CA; run it once
uran web open                            # opens https://uran.localhost:1781
```

Sign in as `uran` with the password you just set. If the page does not load, see [WebUI](web/README.md#前置條件).

## 2. Set up Claude authentication

Choose one:

- **Anthropic API key**: enter `anthropic-api-key` under 「設定 → Secret」 (Settings → Secret).
- **claude.ai account**: run `uran agent` in a terminal, then `/login` inside the session. You sign in once for all chats.

## 3. Chat with an agent

The first `uran start` created an agent named `default`. Click 「新增對話」 (New chat) on the left and type your first message:

```text
Build a countdown timer web page and save it as index.html
```

![A chat with the agent on the left and its browser on the right](assets/screenshots/chat.png)

The page shows the agent's replies and the running tool as they happen.

- **Follow up**: when the turn ends, type the next message, such as "Add a pause button".
- **Add something midway**: you can send while a turn is running. The agent gets the message after its current step. 「立即送出」 (Send now) interrupts it instead.
- **Answer the agent**: when it asks for permission or a choice, click a button in the chat.
- **Suggested replies**: the agent sometimes offers a few replies above the input box. Clicking one fills in the box without sending it.
- **See the result**: say "Open it in the browser and show me". The agent's browser appears beside the chat. First open `default` under 「設定 → 管理環境」 (Settings → Manage environments), tick Playwright in 「環境元件」 (Environment components) and apply. The download is about 1 GB.

The files are in `~/uran-workspace/default` on the host. Read the [warning](#warning-do-not-work-on-the-agents-repos-from-the-host) before opening them. For everything else a chat can do, see [Chats](web/chats.md).

## 4. Hand out work with Coordinator mode

In Coordinator mode, one chat hands work to several threads that run at the same time. The chat you type in is the coordinator chat. Each thread is a separate chat with one job.

Coordinator mode is on for `default`. In the same chat, type:

```text
Open two threads and run them at the same time:
1. Add a dark theme to index.html
2. Write a README.md that explains how to use the page
When both are done, check the results and tell me what changed
```

![The coordinator chat with two threads, one running and one ready for review](assets/screenshots/coordinator.png)

1. The coordinator chat opens the threads. Each one appears as a card with its status and progress.
2. uran wakes the coordinator chat when a thread finishes or gets stuck.
3. The coordinator chat reads the results, decides what to do next, and reports to you.

Click a card to open that thread on the right. You can also talk to it directly.

By default, threads run as the same agent. To hand work to another agent:

1. Add an agent, such as `reviewer`, under 「設定 → 管理 Agent」 (Settings → Manage agents).
2. Open 「模式」 (Modes) for `default`. On the 「指揮」 (Coordinator) card, tick the new agent under 「其他 Agent」 (Other agents), then save.
3. In the chat, say "Ask `reviewer` to check the changes".

The coordinator chat can answer some permission prompts and approvals from its threads for you. 「代你核准」 (Approve for you) on the same card sets which ones. For the rules, see [Threads](web/threads.md).

## 5. Allow sites and packages

Agents reach only the sites on the allowlist and install only the packages on the allowlist. By default, only `api.anthropic.com` and `platform.claude.com` are allowed, because Claude needs them.

To try a site, type:

```text
Run curl -sI https://example.com and tell me the status code
```

The agent reports 403. Go to 「稽核紀錄 → 網站」 (Audit log → Sites), find `example.com` and click 「允許」 (Allow). Ask the agent again, and it gets through.

![The Sites tab of the audit log, with an Allow button next to each blocked site](assets/screenshots/audit.png)

To try a package, type:

```text
Install dayjs with npm
```

uran blocks the install, and the agent requests the package. A number appears on 「待核准」 (Pending approval) in the top bar. Click it, then approve or deny the request.

![The approvals page with a package request and a push that changes CI](assets/screenshots/approvals.png)

You can also add entries yourself under 「網路白名單」 (Network allowlist) and 「套件白名單」 (Package allowlist) in Settings. For the rules, see [CLI](cli/policy.md#uran-networkuran-package).

## 6. Read the audit log

「稽核紀錄」 (Audit log) lists the agents' tool calls, connections, blocked sites and package downloads, and the settings you changed. For the fields, see [Prospero's audit log](../moons/prospero/docs/audit-log.md).

## 7. Stop

You can start and stop the whole system only from a terminal:

```sh
uran stop    # stops the containers and keeps their state for the next uran start
```

`uran down` also removes the containers and networks, which are rebuilt next time. Both keep your settings, the Task List and the workspace.

## Warning: do not work on the agent's repos from the host

The agent writes the files in the workspace, including `.git/config` and hooks. Running `git status`, opening the folder in an IDE or running a `Makefile` on the host can execute commands the agent wrote. Inspect the files inside `uran agent --shell` instead; see [CLI](cli/agents.md#uran-agent).

## Next steps

GitHub, GitLab and flows are off by default and only appear in the WebUI once you turn them on.

| To | In the WebUI | Document |
|---|---|---|
| Let agents use GitHub | 「設定 → 功能」 (Features) | [GitHub](github/README.md) |
| Let agents handle GitLab MRs and issues | 「設定 → 功能」 (Features)<br>「設定 → 任務佇列」 (Task queue) | [GitLab](gitlab/README.md) |
| Change what agents may do with Git | 「設定 → 權限」 (Permissions) | [GitLab settings](gitlab/configuration.md)<br>[GitHub settings](github/configuration.md) |
| Give agents different allowlists | 「設定 → 管理環境」 (Manage environments) | [Environments](cli/agents.md#uran-env) |
| Queue tasks and hand them to agents | 「任務」 (Tasks)<br>「設定 → 工作模式」 (Work modes) | [Work modes](web/modes.md), [Task List](tasks.md) |
| Run multi-agent flows with fixed steps | 「設定 → 功能」 (Features)<br>「流程」 (Flows) | [Flows](web/flows.md) |
| Add skills, plugins or a CLAUDE.md | 「設定 → Claude」 | [Claude settings](claude-settings.md) |
| Open a session in the terminal | | [CLI](cli/agents.md#uran-agent) |
| Learn how the protections work | | [Architecture](architecture.md), [Security](security.md) |
