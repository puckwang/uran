# feature/project-thread-b4ov2l

## 已確定的決定
- [x] 留言開頭預設不顯示「agent 回覆：」 (Puck 2026-12-28)

## 實作規格
- [x] 移除寫死的前綴；agent 與 WebUI 的留言共用 `sanitize_comment`
- [x] 內容開頭的 front matter 分隔線加上跳脫

## 自行決定
- [x] 不新增開關：要標示時用既有的 `gitlab.comment_prefix`
- [x] front matter：固定的前綴原本讓它不會生效，移除後 GitLab 的區塊切分可能與清洗不同，可夾帶 mention
