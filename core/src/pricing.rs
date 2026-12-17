//! 模型單價 (USD / 百萬 token)：WebUI 的金額由 token × 單價計算。
//!
//! 不加總 `claude -p` 的 `result.modelUsage.costUSD`：`--resume` 會還原同一 session 之前的金額，
//! 每回合的值是累計值，加總會重複計算 (實測約 15 倍)。單價為 Anthropic API 的公開價格，調價時更新這裡。
//! cache write 依 TTL：5 分鐘為 input 的 1.25 倍，1 小時為 2 倍。

/// 一個模型的單價：input、output、cache read
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
}

/// 名稱前綴 (去掉 `claude-`) → 單價；較長的前綴在前 (`opus-5-5` 先於 `opus-5`)。
/// Fable 5.1、Fable 5、Haiku 5.5 官方只列 input、output，cache read 以 input 的 0.1 倍估計；
/// Haiku 5.5 超過 100k token 的 prompt 加價未計
const PRICES: &[(&str, Price)] = &[
    ("fable-5-2", p(8.0, 40.0, 0.20)),
    ("mythos-5-2", p(8.0, 40.0, 0.20)),
    ("fable-5-1", p(10.0, 50.0, 1.0)),
    ("mythos-5-1", p(10.0, 50.0, 1.0)),
    ("fable-5", p(10.0, 50.0, 1.0)),
    ("opus-5-5", p(4.0, 20.0, 0.20)),
    ("opus-5", p(5.0, 25.0, 0.50)),
    ("opus-4", p(5.0, 25.0, 0.50)),
    ("sonnet-5-5", p(2.0, 10.0, 0.10)),
    ("sonnet-5", p(2.0, 10.0, 0.20)),
    ("sonnet-4", p(3.0, 15.0, 0.30)),
    ("haiku-5-5", p(0.10, 0.50, 0.01)),
    ("haiku-4", p(1.0, 5.0, 0.10)),
];

const fn p(input: f64, output: f64, cache_read: f64) -> Price {
    Price {
        input,
        output,
        cache_read,
    }
}

/// 模型名稱 (`claude-opus-5-5`、`opus-5-5[1m]` 等) 的單價；不認得的為 `None`
pub fn price(model: &str) -> Option<Price> {
    let m = model.trim().to_ascii_lowercase();
    let m = m.strip_prefix("claude-").unwrap_or(&m);
    PRICES
        .iter()
        .find(|(prefix, _)| {
            m.strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || !rest.starts_with(|c: char| c.is_ascii_digit()))
        })
        .map(|(_, p)| *p)
}

/// 一組 token 的用量
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    /// cache write 的總數 (含 1 小時)
    pub cache_creation: u64,
    /// 其中 1 小時 TTL 的 cache write
    pub cache_creation_1h: u64,
}

/// 金額 (USD)；模型不認得時為 `None`
pub fn cost(model: &str, t: &Tokens) -> Option<f64> {
    let p = price(model)?;
    let h1 = t.cache_creation_1h.min(t.cache_creation);
    let m5 = t.cache_creation - h1;
    let usd = t.input as f64 * p.input
        + t.output as f64 * p.output
        + t.cache_read as f64 * p.cache_read
        + m5 as f64 * p.input * 1.25
        + h1 as f64 * p.input * 2.0;
    Some(usd / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn names_match_the_longest_prefix() {
        assert_eq!(price("claude-opus-5-5").unwrap().input, 4.0);
        assert_eq!(price("opus-5-5[1m]").unwrap().input, 4.0);
        assert_eq!(price("claude-opus-5").unwrap().input, 5.0);
        assert_eq!(price("claude-opus-4-8").unwrap().input, 5.0);
        assert_eq!(price("CLAUDE-SONNET-5-5").unwrap().cache_read, 0.10);
        assert_eq!(price("claude-sonnet-5").unwrap().cache_read, 0.20);
        assert_eq!(price("claude-haiku-4-5-20251001").unwrap().input, 1.0);
        // 前綴後面緊接數字的不算 (`opus-5-50` 不是 `opus-5-5`)
        assert_eq!(price("claude-opus-5-50").unwrap().input, 5.0);
        assert_eq!(price("claude-fable-52"), None);
        for bad in ["", "gpt-5", "claude-", "opus", "claude-opus-6"] {
            assert_eq!(price(bad), None, "{bad}");
        }
    }

    #[test]
    fn cost_splits_cache_write_by_ttl() {
        // 1M 各類 token (opus-5-5)：input 4 + output 20 + read 0.2 + 5m 5 + 1h 8
        let t = Tokens {
            input: 1_000_000,
            output: 1_000_000,
            cache_read: 1_000_000,
            cache_creation: 2_000_000,
            cache_creation_1h: 1_000_000,
        };
        assert!(close(cost("claude-opus-5-5", &t).unwrap(), 37.2));
        // 1h 大於總數時以總數為上限：2M 全是 1h → 16
        let t = Tokens {
            cache_creation: 2_000_000,
            cache_creation_1h: 9_000_000,
            ..Tokens::default()
        };
        assert!(close(cost("claude-opus-5-5", &t).unwrap(), 16.0));
        assert_eq!(cost("unknown", &t), None);
    }

    #[test]
    fn matches_claude_code_cost_for_a_real_session() {
        // session 2926dd8c (opus-5-5)：Claude Code 的 /cost 為 $21.60。主 session 的 cache write 為 1 小時、
        // subagent 為 5 分鐘 (jsonl 依 message.id 去重)
        let main = Tokens {
            input: 300,
            output: 124_000,
            cache_read: 16_750_000,
            cache_creation: 330_000,
            cache_creation_1h: 330_000,
        };
        let subs = Tokens {
            input: 158,
            output: 177_000,
            cache_read: 23_100_000,
            cache_creation: 1_020_000,
            cache_creation_1h: 0,
        };
        let total = cost("claude-opus-5-5", &main).unwrap() + cost("claude-opus-5-5", &subs).unwrap();
        // 0.0012 + 2.48 + 3.35 + 2.64 = 8.4712；0.000632 + 3.54 + 4.62 + 5.1 = 13.260632
        assert!(close(total, 21.731832), "{total}");
    }
}
