import { useState, type FormEvent } from "react";
import { ApiError, login } from "../api/client";
import { Btn, Txt } from "../components/ui";
import { useBusy } from "../lib/useApi";
import { checkPassword, checkUsername } from "../lib/validate";

export function Login({ onLogin }: { onLogin: (user: string) => void }) {
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const { busy, run } = useBusy();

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
        else if (err instanceof ApiError && err.status === 429) setError("嘗試太多次，請稍後再試");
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
            <Txt value={error} />
          </div>
        )}
        <Btn type="submit" primary busy={busy}>
          登入
        </Btn>
      </form>
    </div>
  );
}
