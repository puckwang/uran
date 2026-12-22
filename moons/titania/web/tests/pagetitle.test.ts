import { expect, it } from "vitest";
import { pageTitle } from "../src/lib/pageTitle";

it("分頁標題：名稱 · 頁名", () => {
  expect(pageTitle("", "設定")).toBe("設定");
  expect(pageTitle("網路白名單", "設定")).toBe("網路白名單 · 設定");
  expect(pageTitle("設定", "設定")).toBe("設定");
});
