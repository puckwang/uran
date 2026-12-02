//! 隨機值 (OS 的 CSPRNG)。取不到亂數時 panic：寧可停止也不用可預測的值 (fail closed)。

pub fn bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("the OS random number generator is unavailable");
    b
}

/// 小寫 hex
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 15)] as char);
    }
    s
}

/// 每次回應用的 CSP nonce：128 bit，base64
pub fn nonce() -> String {
    crate::base64::encode(&bytes::<16>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_lengths() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(hex(&bytes::<32>()).len(), 64);
        assert_ne!(bytes::<32>(), bytes::<32>());
        // 16 bytes → 24 個 base64 字元 (含 2 個 `=`)
        let n = nonce();
        assert_eq!(n.len(), 24);
        assert!(n.ends_with("=="));
        assert_ne!(nonce(), nonce());
    }
}
