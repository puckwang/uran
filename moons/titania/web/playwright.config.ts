import { defineConfig } from "@playwright/test";

const port = 4781;
// 沒有 @types/node：從 globalThis 讀環境變數
const env = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env ?? {};

export default defineConfig({
  testDir: "e2e",
  testMatch: "*.spec.ts",
  fullyParallel: false,
  workers: 1,
  reporter: "list",
  use: {
    baseURL: `http://localhost:${port}`,
    trace: "off",
    launchOptions: {
      // 設為空字串時用 Playwright 自己的瀏覽器 (CI 的官方 image)
      executablePath: (env.URAN_CHROMIUM ?? "/opt/pw-browsers/chromium") || undefined,
    },
  },
  webServer: {
    command: `node e2e/server.mjs ${port}`,
    url: `http://localhost:${port}/healthz`,
    reuseExistingServer: false,
    timeout: 20_000,
  },
});
