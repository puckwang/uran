<p align="center"><img src="docs/assets/uran-logo.svg" width="160" alt="uran logo"></p>

# uran

English | [台灣中文](README.zh-tw.md)

> [!WARNING]
> uran is a testing release. Commands, settings and behavior may change significantly between versions.
> The documents under `docs/` are written in Traditional Chinese (Taiwan); English translations are in progress.

A sandbox for AI agents. `uran start` brings up the whole system, and `uran agent` opens a Claude Code session inside an isolated container.

> Named after Uranus (Ouranos). The supporting services are named after its moons; see the table below.

## Protections

| When the agent tries to | uran |
|---|---|
| Reach the network | Routes through egress and allows only the domain allowlist |
| Install packages | Routes through Portia and allows only the package allowlist |
| Change its rules or settings | Mounts the managed settings read-only |
| Get the GitLab token, the GitHub App key or private registry credentials | Never puts them in the agent container |
| Change CI, force-push, or take another agent's task | Stops and waits for your approval |
| Connect, download packages, or call tools | Records it in the audit log |

Details and known risks: [Security](docs/security.md).

## Quick start

Requires macOS on Apple Silicon and Podman or Docker. Install with Homebrew (`brew install puckwang/tap/uran`), or see [Installation](docs/installation.md).

```sh
uran web passwd                          # set the WebUI password (user: uran)
uran config set web.enabled true --yes
uran start                               # builds the images on first run (a few minutes)
uran web trust                           # run the printed command to trust the local CA (once)
uran web open                            # https://uran.localhost:1781
```

From there, use the WebUI to set up authentication, create agents, hand out tasks, allow sites and packages, approve requests and read the audit log. You can also run `uran agent` to open a Claude Code session in the terminal. Full walkthrough: [Quick start](docs/quickstart.md).

## Documentation

The documentation under `docs/` is written in Traditional Chinese.

| To learn | Document |
|---|---|
| How to install, upgrade, and uninstall | [Installation](docs/installation.md) |
| How to run your first agent | [Quick start](docs/quickstart.md) |
| How the system fits together | [Architecture](docs/architecture.md) |
| Task List, approvals, usage, decoys | [Task List](docs/tasks.md) |
| Trust boundaries, credentials, known risks | [Security](docs/security.md) |
| The commands | [CLI](docs/cli/README.md): [Agents and Environments](docs/cli/agents.md), [Tasks and approvals](docs/cli/tasks.md), [Network and packages](docs/cli/policy.md), [SSH](docs/cli/ssh.md), [Claude settings](docs/cli/claude.md) |
| Data directory, settings, secrets | [Configuration](docs/configuration.md) |
| Layers of Claude settings | [Claude settings](docs/claude-settings.md) |
| The web admin UI | [WebUI](docs/web/README.md), [Data validation](docs/web/validation.md), [Shared components](docs/web/components.md), [GitLab page](docs/web/gitlab.md) |
| Designing multi-agent flows | [Flows](docs/web/flows.md) |
| Running work on a schedule | [Schedules](docs/web/schedules.md) |
| Reviewing decisions the agent made on its own | [Confirmations](docs/web/confirmations.md) |
| What agents learned from rough turns, and repeated problems | [Self-improvement](docs/improve.md) |
| Letting agents clone, push and open PRs on GitHub without a token | [GitHub](docs/github/README.md), [Create the GitHub App](docs/github/README.md#建立-github-app) |
| Letting agents handle GitLab MRs and issues | [GitLab](docs/gitlab/README.md), [Create the bot token](docs/gitlab/README.md#建立-bot-token) |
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

## Feedback

Please open an issue. External pull requests are not accepted at this time; see [CONTRIBUTING.md](CONTRIBUTING.md). Report vulnerabilities privately; see [SECURITY.md](SECURITY.md).

## License

[Apache-2.0](LICENSE)
