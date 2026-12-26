# 安裝

uran 只有一個 binary。compose、預設設定與各容器的原始碼都內嵌在裡面，第一次 `uran start` 在本機建置 image。裝好後的第一個 session 見 [quickstart.md](quickstart.md)。

## 需求

- **主機**：macOS (Apple Silicon)，或 Linux (x86-64、arm64，glibc 2.35 以上，例如 Ubuntu 22.04、Debian 12)
    - Linux 上只以 Docker Engine 測過；目前的帳號要能直接執行 `docker` (加入 `docker` 群組，等同該主機的 root)
- **容器引擎**：Podman 或 Docker，服務要在執行
- **compose**：Docker Compose
    - Podman 不支援 podman-compose，設定見下方
- **資源**：agent 容器預設 8 GB 記憶體、4 個 CPU
    - 調整見 [`agent.memory`、`agent.cpus`](configuration.md#agent-容器)
    - 容器引擎的 VM 記憶體要大於 `agent.memory`，否則負載高時 agent 的程序會被 VM 終止
- **Claude**：Anthropic API key 或 claude.ai 帳號

建置 image 時會連線下列網站。之後執行時，agent 只連得到白名單內的網站，見 [security.md](security.md#信任邊界)。

| 網站 | 用途 |
|---|---|
| `docker.io` | base image；選了[環境元件](architecture.md#環境元件)時另有 Node.js、Python、Rust 的官方 image |
| `mcr.microsoft.com` | 選了 .NET、Playwright 的環境元件時的官方 image |
| crates.io | 編譯衛星的 Rust 相依 |
| Alpine、Ubuntu 套件庫 | 系統套件 |
| `registry.npmjs.org` | Claude Code、程式分析工具；啟用 WebUI 時另有前端的建置工具與 Artifact 用的 Mermaid |
| `api.nuget.org` | C# 的 language server，只在 `agent.lsp` 含 `csharp` 時 |

## 準備容器引擎

| 引擎 | 準備 |
|---|---|
| Docker | 啟動 Docker Desktop 或其他 Docker 服務；Linux 安裝 Docker Engine 與 compose plugin |
| Podman | 啟動 Podman machine，再把 compose provider 設為 Docker Compose |

VM 的記憶體：Docker Desktop 在 Settings > Resources 調整。Podman 用下列指令，單位為 MiB：

```sh
podman machine stop
podman machine set --memory 10240
podman machine start
```

Podman 的 compose provider：

```sh
brew install docker-compose
# 在 ~/.config/containers/containers.conf 加入，已有 [engine] 段落時只加第二行
[engine]
compose_providers = ["/opt/homebrew/bin/docker-compose"]
```

```sh
podman compose version   # 應顯示 Docker Compose version …
```

- 執行中重建 `~/.uran` 或 workspace 後，要重啟 Podman machine，見 [CLI](cli/README.md#podman)。
- 兩種引擎都在時，uran 優先用 Podman；啟動過後沿用同一個，直到 `uran down`。要固定用 Docker 時執行 `uran config set engine docker`；已用另一個引擎啟動過時，先 `uran down`。
- 偵測規則見 [CLI](cli/README.md#共通行為)。

## 安裝 binary

macOS 用 Homebrew 或手動下載 Release，Linux 手動下載。

### Homebrew

```sh
brew install puckwang/tap/uran
```

- 要寫完整名稱：Homebrew 6.0 起，第三方 tap 的 formula 要先信任才能安裝，完整名稱會只信任這一個 formula
- formula 在 [puckwang/homebrew-tap](https://github.com/puckwang/homebrew-tap) 的 `Formula/uran.rb`，由 release workflow 在每次釋出後更新為該版 `uran-macos-arm64.tar.gz` 的網址與 SHA-256
- brew 下載後比對 formula 的 SHA-256，不符就不安裝
- formula 安裝的 binary 不會被加上下載標記，不需要 `xattr`
- 要確認由誰建置時，見[確認來源](#選用確認來源)
- `THIRD-PARTY-LICENSES` 裝在 `$(brew --prefix)/share/doc/uran/`

### 手動下載

下載最新的 Release，比對 SHA-256 後裝到 `~/.local/bin` (要在 `PATH` 中)。

macOS：

```sh
f=uran-macos-arm64.tar.gz
url=https://github.com/puckwang/uran/releases/latest/download
curl -fLO "$url/$f" -O "$url/$f.sha256" \
  && shasum -a 256 -c "$f.sha256" \
  && tar -xzf "$f" uran \
  && mkdir -p ~/.local/bin && mv uran ~/.local/bin/
```

Linux (x86-64、arm64)：

```sh
f="uran-linux-$(uname -m | sed 's/_/-/; s/aarch64/arm64/').tar.gz"
url=https://github.com/puckwang/uran/releases/latest/download
curl -fLO "$url/$f" -O "$url/$f.sha256" \
  && sha256sum -c "$f.sha256" \
  && tar -xzf "$f" uran \
  && mkdir -p ~/.local/bin && mv uran ~/.local/bin/
```

- 任一步失敗就停止，不會安裝
- 要固定版本時，`latest/download` 換成 `download/v<版本>`
- macOS 以瀏覽器下載時會加上下載標記，而 binary 沒有 Apple 簽章：安裝後執行 `xattr -d com.apple.quarantine ~/.local/bin/uran`
- tarball 內另有 `THIRD-PARTY-LICENSES`：binary 使用的第三方套件授權，Release 也單獨附上

### 選用：確認來源

SHA-256 和檔案放在同一個 Release，只能確認下載完整。要確認檔案由這個 repo 的 release workflow 建置，用 [GitHub CLI](https://cli.github.com) (`gh`，要登入) 驗證下載的 tarball：

```sh
gh attestation verify "$f" --repo puckwang/uran
```

自行編譯見 [development.md](development.md#release-的-binary)。

## 確認安裝

```sh
uran status
```

看到容器狀態表示 uran 找到了容器引擎。找不到時，錯誤訊息會說明哪個引擎不能用與原因。

## 升級

以舊的 tap `puckwang/uran` 安裝的，先[換到新的 tap](#從舊的-homebrew-tap-換過來)。

換掉 binary (Homebrew 執行 `brew upgrade uran`)，再執行 `uran start`。

- **image**：內嵌內容有變的 image 自動重建
- **core daemon**：自動重啟
    - 任務、對話或 Thread 的回合仍在執行時不重啟，只警告：回合結束後要再執行一次 `uran start`，或在 WebUI 按[套用並重啟](web/README.md#重啟)，否則 daemon 與 WebUI 一直是舊版 (`uran status` 與 WebUI 的待辦會標示)
    - 設定或秘密也改變時照常重啟，並列出被中斷的回合數
- **設定**：`settings.toml` 自動遷移，原檔先備份
    - 會放寬權限的遷移要 `uran config migrate --yes` 才套用，見 [configuration.md](configuration.md#設定遷移)

Claude Code 與環境元件不跟著 binary 升級：

- **只更新 Claude Code**：`uran update claude`，見 [CLI](cli/README.md#uran-update)
- **Claude Code、系統套件與 Playwright 的 Chromium**：`uran start --rebuild`，見 [CLI](cli/README.md#uran-start---rebuild-與-claude-code-版本)

uran 每天查一次新版並通知，`uran config set updates.check false` 關閉。

### 從舊的 Homebrew tap 換過來

`brew tap` 列出 `puckwang/uran` 時執行一次，否則 `brew upgrade uran` 不會再有新版：

```sh
brew update
brew tap puckwang/tap
brew trust puckwang/tap/uran
brew reinstall uran
brew untap puckwang/uran
```

再執行 `uran start`。`~/.uran` 與 workspace 不受影響。`brew trust` 需要 Homebrew 6.0 以上。

## 移除

```sh
uran down                                   # 停止並移除容器與網路，有 session 時拒絕
rm ~/.local/bin/uran                        # Homebrew 安裝的執行 brew uninstall uran && brew untap puckwang/tap
```

`uran down` 保留下列資料。要一併刪除時再手動移除：

| 資料 | 位置 | 刪除 |
|---|---|---|
| 設定、秘密、Task List、主機稽核 | `~/.uran` | `rm -rf ~/.uran` |
| agent 的工作區 | `~/uran-workspace` | 先確認沒有要留的 repo |
| 稽核紀錄、db 的資料 | volume `uran_audit-egress`、`uran_audit-claude`、`uran_portia-audit`、`uran_db-data` | `podman volume rm …` |
| 套件檢查的漏洞資料 | volume `uran_cressida-data` | 同上；之後自動重新下載 |
| 環境元件 | volume `uran_env-components` | 同上；之後以 `uran env components <名稱> update --yes` 重新安裝 |
| uran 建置的 image | 標籤 `io.uran.image=uran` | `podman image prune -a --filter label=io.uran.image=uran` |
| base image | `docker.io` 下載的 image | `podman image rm …` |

用 Docker 時把 `podman` 換成 `docker`。設定過 `URAN_HOME` 或 `workspace` 時，改刪設定的位置。
