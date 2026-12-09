import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// CSP (docs/web/README.md)：只允許帶 nonce 的外部 script 與 stylesheet，所以
// - 不產生 inline script (modulepreload polyfill 關閉)
// - 不拆分 CSS、不用動態 import，避免執行期插入 <link>/<script>
// - 不把小檔內嵌成 data: (assetsInlineLimit 0)
export default defineConfig({
  plugins: [react()],
  base: "/",
  build: {
    outDir: "dist",
    emptyOutDir: true,
    target: "es2022",
    modulePreload: false,
    cssCodeSplit: false,
    assetsInlineLimit: 0,
    sourcemap: false,
  },
});
