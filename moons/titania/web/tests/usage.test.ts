import { describe, expect, it } from "vitest";
import { agentMemLimit, cpuShare, formatBytes, formatCpu, formatDuration, percentOf, secondsLeft, usageTone, worstTone } from "../src/lib/usage";

describe("usage", () => {
  it("色調門檻：80% 黃、90% 紅 (含等於)", () => {
    expect(usageTone(79.49)).toBe("ok");
    expect(usageTone(80)).toBe("warn");
    expect(usageTone(89.49)).toBe("warn");
    expect(usageTone(90)).toBe("bad");
    expect(usageTone(100)).toBe("bad");
    expect(usageTone(null)).toBe("ok");
    expect(usageTone(Number.NaN)).toBe("ok");
  });

  it("色調以四捨五入後的整數判斷 (與圓餅顯示的值一致)", () => {
    // 89.6% 顯示為 90% → 紅；79.5% 顯示為 80% → 黃
    expect(usageTone(89.6)).toBe("bad");
    expect(usageTone(89.5)).toBe("bad");
    expect(usageTone(79.5)).toBe("warn");
    expect(usageTone(79.4)).toBe("ok");
  });

  it("最嚴重的色調", () => {
    expect(worstTone([])).toBe("ok");
    expect(worstTone([10, null, 50])).toBe("ok");
    expect(worstTone([10, 85, 20])).toBe("warn");
    expect(worstTone([85, 95, 10])).toBe("bad");
    expect(worstTone([null, 89.6])).toBe("bad");
  });

  it("Agent 的 RAM 以所在 Environment 的容器的上限為 100%", () => {
    const c = (name: string, mem_limit: number | null) => ({ name, state: "running", cpu_x10: 0, mem_used: 0, mem_limit, swap_used: null, swap_total: null, net_rx: null, net_tx: null, pids: null, ports: "" });
    const sys = { containers: [c("egress", 100), c("agent", 8 * 1024 ** 3), c("agent-env-web", 4 * 1024 ** 3)], cpus: 4, mem_total: 16 * 1024 ** 3, swap_total: null, swap_used: null };
    expect(agentMemLimit(sys, "default")).toBe(8 * 1024 ** 3);
    // 2.4 GiB / 8 GiB = 30%
    expect(percentOf(2.4 * 1024 ** 3, agentMemLimit(sys, "default"))).toBeCloseTo(30, 10);
    // 其他 Environment：該 Environment 的容器 (default 停止時也有值)；1 GiB / 4 GiB = 25%
    const webOnly = { ...sys, containers: [c("egress", 100), c("agent-env-web", 4 * 1024 ** 3)] };
    expect(agentMemLimit(webOnly, "web")).toBe(4 * 1024 ** 3);
    expect(percentOf(1024 ** 3, agentMemLimit(webOnly, "web"))).toBe(25);
    expect(agentMemLimit(webOnly, "default")).toBeNull();
    expect(agentMemLimit(sys, "api")).toBeNull();
    // 名稱完全相等 (Environment 名稱不是容器名稱)
    expect(agentMemLimit(sys, "agent")).toBeNull();
    expect(agentMemLimit({ ...sys, containers: [c("egress", 100)] }, "default")).toBeNull();
    expect(agentMemLimit({ ...sys, containers: [c("agent", null)] }, "default")).toBeNull();
    expect(agentMemLimit(null, "default")).toBeNull();
  });

  it("百分比與 CPU 占比的精確值", () => {
    expect(percentOf(1, 4)).toBe(25);
    expect(percentOf(5, 4)).toBe(100);
    expect(percentOf(1, 0)).toBeNull();
    expect(percentOf(null, 4)).toBeNull();
    // 4 核，CPU 200% (x10 = 2000) → 50%
    expect(cpuShare(2000, 4)).toBe(50);
    // 核數不明時以 1 核計
    expect(cpuShare(125, null)).toBe(12.5);
    expect(cpuShare(null, 4)).toBeNull();
  });

  it("顯示格式", () => {
    // 數字與長條同一個基準：占全部 CPU 的百分比 (4 核、單核 183.5% → 45.875% → 45.9%)
    expect(formatCpu(1835, 4)).toBe("45.9%");
    expect(formatCpu(1520, 4)).toBe("38.0%");
    expect(formatCpu(125, null)).toBe("12.5%");
    expect(formatCpu(0, 4)).toBe("0.0%");
    expect(formatCpu(null, 4)).toBe("—");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KiB");
    expect(formatBytes(1_610_612_736)).toBe("1.5 GiB");
    // 100 以上不顯示小數
    expect(formatBytes(310 * 1024 * 1024)).toBe("310 MiB");
    expect(formatBytes(104_805_171)).toBe("99.9 MiB");
    expect(formatBytes(104_815_657)).toBe("100 MiB");
    expect(formatBytes(-1)).toBe("—");
    expect(formatDuration(59)).toBe("59 秒");
    expect(formatDuration(60)).toBe("1 分");
    expect(formatDuration(3 * 3600 + 5 * 60 + 9)).toBe("3 小時 5 分");
    expect(formatDuration(2 * 86400 + 4 * 3600)).toBe("2 天 4 小時");
    expect(secondsLeft(10_500, 1_000)).toBe(9);
    expect(secondsLeft(1_000, 10_000)).toBe(0);
    expect(secondsLeft(null)).toBeNull();
  });
});
