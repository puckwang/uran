import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { restoreDrafts } from "./lib/chatDrafts";
import { initTheme } from "./lib/theme";
import "./styles/base.css";
import "./styles/shell.css";
import "./styles/ui.css";
import "./styles/pages.css";

// 最早期 (render 之前) 套用存起來的主題，初次載入不閃爍；CSP 下只能以 JS 設定屬性
initTheme();
// 上一個頁面「重新整理」前暫存的草稿：最先讀回並刪除
restoreDrafts();

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </StrictMode>,
  );
}
