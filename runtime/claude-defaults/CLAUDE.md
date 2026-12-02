# 個人層級指示

所有 agent 共用的個人偏好 (例如回覆語言、commit 風格)。在主機上的 `~/.uran/claude/CLAUDE.md` 維護
(`uran config edit claude`)，唯讀掛載為容器內的 `~/.claude/CLAUDE.md`，agent 不能修改；`uran start` 後套用。
共用的安全規則由 uran 維護 (`/etc/claude-code/CLAUDE.md`)，這裡不需要重複。
