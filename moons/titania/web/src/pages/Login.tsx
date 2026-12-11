import { useEffect, useState, type FormEvent } from "react";
import { ApiError, login } from "../api/client";
import { Btn, Txt } from "../components/ui";
import { useBusy } from "../lib/useApi";
import { checkPassword, checkUsername } from "../lib/validate";

export function Login({ onLogin }: { onLogin: (user: string) => void }) {
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const { busy, run } = useBusy();
  // 嘗試太多次 (429)：到這個時間 (Date.now) 前停用登入鈕並倒數
  const [until, setUntil] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const wait = until === null ? 0 : Math.max(0, Math.ceil((until - now) / 1000));
  useEffect(() => {
    if (until === null) return;
    const id = window.setInterval(() => {
      const t = Date.now();
      setNow(t);
      if (t >= until) {
        setUntil(null);
        setError(null);
      }
    }, 250);
    return () => window.clearInterval(id);
  }, [until]);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    // 帳號或密碼不合格式時不分是哪一個 (與伺服器的回應一致)
    if (checkUsername(user) || checkPassword(password)) {
      setError("帳號或密碼錯誤");
      return;
    }
    await run(async () => {
      setError(null);
      try {
        await login(user, password);
        setPassword("");
        onLogin(user);
      } catch (err) {
        if (err instanceof ApiError && err.status === 401) setError("帳號或密碼錯誤");
        else if (err instanceof ApiError && err.status === 429) {
          if (err.retryAfter !== undefined) {
            const t = Date.now();
            setNow(t);
            setUntil(t + err.retryAfter * 1000);
          }
          setError("嘗試太多次");
        }
        else setError(err instanceof ApiError ? err.message : "登入失敗");
      }
    });
  };

  return (
    <div className="login">
      <form className="login-card" onSubmit={submit} noValidate>
        <img src="/uran-logo.svg" width={64} height={64} alt="" />
        <h1>uran</h1>
        <input name="username" autoComplete="username" placeholder="帳號" aria-label="帳號" value={user} onChange={(e) => setUser(e.target.value)} autoFocus spellCheck={false} autoCapitalize="none" maxLength={32} />
        <input name="password" type="password" autoComplete="current-password" placeholder="密碼" aria-label="密碼" value={password} onChange={(e) => setPassword(e.target.value)} />
        {error && (
          <div className="login-err" role="alert">
            <Txt value={wait > 0 ? `${error}，${wait} 秒後可再試` : error === "嘗試太多次" ? "嘗試太多次，請稍後再試" : error} />
          </div>
        )}
        <Btn type="submit" primary busy={busy} disabled={wait > 0}>
          {wait > 0 ? `登入 (${wait})` : "登入"}
        </Btn>
      </form>
    </div>
  );
}
