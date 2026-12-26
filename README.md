<p align="center"><img src="docs/assets/uran-logo.svg" width="160" alt="uran logo"></p>

# uran

English | [台灣中文](README.zh-tw.md)

> [!WARNING]
> uran is a testing release. Commands, settings and behavior may change significantly between versions.
> The WebUI and the documents under `docs/` are in Traditional Chinese (Taiwan). Only this README and the [Quick start](docs/quickstart.en.md) are in English.

Run Claude Code in a sandbox on your Mac. You give instructions and follow progress in the browser, and approve high-risk actions yourself.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screenshots/hero-dark.png">
  <img src="docs/assets/screenshots/hero-light.png" alt="A coordinator chat hands three jobs to three agents; the panel on the right shows the progress of each thread">
</picture>

> Named after Uranus (Ouranos). The supporting services are named after its moons; see the table below.

## Features

- **Isolation**: Agents run in a container with no direct internet access. The workspace is the only part of your projects they can see. They can reach only the sites on your allowlist.
- **Permissions**: Each agent has its own tool permissions. You set clone, push, comment and other Git operations to allow, ask or deny. The ones set to ask wait for your approval.
- **Security**: GitLab tokens, the GitHub App key and private registry credentials never enter the agent container. Connections, package downloads and tool calls are recorded in the audit log.
- **Integrations**: Agents handle GitLab merge requests and issues, and clone, push and open pull requests on GitHub. From npm, NuGet, PyPI and private registries, they can install only allowlisted packages.
- **Coordinator**: One chat hands work to several agents at the same time, with one thread per job. When a thread finishes or gets stuck, the chat checks the result and reports to you.

<p>
  <img src="docs/assets/screenshots/approvals.png" width="49%" alt="The inbox with a package request and a push that changes CI">
  <img src="docs/assets/screenshots/audit.png" width="49%" alt="The audit log, where a blocked site can be allowed">
</p>

How it works: [Architecture](docs/architecture.md). Trust boundaries and known risks: [Security](docs/security.md).

## Quick start

Requires macOS on Apple Silicon or Linux, and Podman or Docker. On macOS install with Homebrew (`brew install puckwang/tap/uran`); for Linux see [Installation](docs/installation.md).

```sh
uran web passwd                          # set the WebUI password (user: uran)
uran config set web.enabled true --yes
uran start                               # builds the images on first run (a few minutes)
uran web trust                           # run the printed command to trust the local CA (once)
uran web open                            # https://uran.localhost:1781
```

Next, set up Claude authentication and click 「新增對話」 (New chat) to give your first instruction. Full walkthrough: [Quick start](docs/quickstart.en.md). If you prefer the terminal, `uran agent` opens a Claude Code session there.

## Documentation

Except for the Quick start, the documents below are in Traditional Chinese.

| To learn | Document |
|---|---|
| How to install, upgrade, and uninstall | [Installation](docs/installation.md) |
| How to run your first agent | [Quick start](docs/quickstart.en.md) |
| How to chat, and let one chat coordinate several threads | [Chats](docs/web/chats.md), [Threads](docs/web/threads.md) |
| How the system fits together | [Architecture](docs/architecture.md), [Chinese–English glossary](docs/architecture.md#名詞) |
| Task List, approvals, usage, decoys | [Task List](docs/tasks.md) |
| Trust boundaries, credentials, known risks | [Security](docs/security.md) |
| The commands | [CLI](docs/cli/README.md): [Agents and Environments](docs/cli/agents.md), [Tasks and approvals](docs/cli/tasks.md), [Network and packages](docs/cli/policy.md), [SSH](docs/cli/ssh.md), [Claude settings](docs/cli/claude.md) |
| Backups and restoring them | [Backup](docs/backup.md) |
| Using uran on other computers | [Remote uran](docs/hosts.md) |
| Encrypting secrets and keys, removing a computer | [Encryption](docs/encryption.md) |
| Data directory, settings, secrets | [Configuration](docs/configuration.md) |
| Layers of Claude settings | [Claude settings](docs/claude-settings.md) |
| The web admin UI | [WebUI](docs/web/README.md), [Data validation](docs/web/validation.md), [Shared components](docs/web/components.md), [GitLab page](docs/web/gitlab.md) |
| Pages, diagrams and dev sites the agent shows you | [Artifacts and project sites](docs/web/artifacts.md) |
| Designing multi-agent flows | [Flows](docs/web/flows.md) |
| Directing every agent from one page with @mentions | [Lobby](docs/web/lobby.md) |
| Running work on a schedule | [Schedules](docs/web/schedules.md) |
| Reviewing the agent's GitLab comments and labels before they are sent | [Reviews](docs/web/reviews.md) |
| Reviewing decisions the agent made on its own | [Confirmations](docs/web/confirmations.md) |
| What agents learned from rough turns, and repeated problems | [Self-improvement](docs/improve.md) |
| Letting agents clone, push and open PRs on GitHub without a token | [GitHub](docs/github/README.md), [Create the GitHub App](docs/github/README.md#建立-github-app) |
| Letting agents handle GitLab MRs and issues | [GitLab](docs/gitlab/README.md), [Create the bot token](docs/gitlab/README.md#建立-bot-token) |
| Connect agents to external MCP servers | [MCP servers](docs/mcp-servers.md) |
| What agents can do through MCP, and what needs your approval | [MCP tools](docs/mcp-tools.md) |
| Checking changed packages: vulnerabilities, licenses, new releases | [Package checks](docs/packages.md) |
| The agent's LSP and sensitive-call list | [Code analysis tools](docs/code-analysis.md) |
| How to build, test, and release | [Development](docs/development.md) |
| Changes in each version | [CHANGELOG](CHANGELOG.md) (0.2.0 and earlier: [CHANGELOG-archive](CHANGELOG-archive.md)) |
| What is not implemented yet | [Roadmap](docs/roadmap.md) |
| Decisions and specs agreed for each change | [Change records](.teiso/changes/) |

| Moon | Role | Documents |
|---|---|---|
| [Ariel](moons/ariel) | Egress | [Architecture](moons/ariel/docs/architecture.md), [Configuration](moons/ariel/docs/configuration.md), [Audit log](moons/ariel/docs/audit-log.md), [Development](moons/ariel/docs/development.md) |
| [Portia](moons/portia) | Packages | [Architecture](moons/portia/docs/architecture.md), [Configuration](moons/portia/docs/configuration.md), [Audit log](moons/portia/docs/audit-log.md), [Deployment](moons/portia/docs/deployment.md), [Development](moons/portia/docs/development.md) |
| [Prospero](moons/prospero) | Audit | [Architecture](moons/prospero/docs/architecture.md), [Configuration](moons/prospero/docs/configuration.md), [Audit log](moons/prospero/docs/audit-log.md), [Development](moons/prospero/docs/development.md) |
| [Miranda](moons/miranda) | Relays messages between the agent and core | [Architecture](moons/miranda/docs/architecture.md), [Protocol](moons/miranda/docs/protocol.md), [Development](moons/miranda/docs/development.md) |
| [Cressida](moons/cressida) | Package checks: vulnerabilities, licenses, sources | [Architecture](moons/cressida/docs/architecture.md), [Protocol](moons/cressida/docs/protocol.md) |
| [Oberon](moons/oberon) | Optional GitLab and GitHub connector | [Architecture](moons/oberon/docs/architecture.md), [Protocol](moons/oberon/docs/protocol.md), [Development](moons/oberon/docs/development.md) |
| [Titania](moons/titania) | Optional WebUI | [Architecture](moons/titania/docs/architecture.md), [Protocol](moons/titania/docs/protocol.md), [Development](moons/titania/docs/development.md) |
| [Umbriel](moons/umbriel) | HTTPS addresses for dev servers in the containers | [Architecture](moons/umbriel/docs/architecture.md), [Protocol](moons/umbriel/docs/protocol.md), [Development](moons/umbriel/docs/development.md) |

## Feedback

Please open an issue. External pull requests are not accepted at this time; see [CONTRIBUTING.md](CONTRIBUTING.md). Report vulnerabilities privately; see [SECURITY.md](SECURITY.md).

## License

[Apache-2.0](LICENSE)
