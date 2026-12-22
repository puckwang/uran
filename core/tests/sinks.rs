//! `uran-sinks` (agent image 內的敏感呼叫清單，docs/code-analysis.md) 的整合測試：以 ast-grep 執行
//! `runtime/agent/sinks` 的腳本與規則，比對完整輸出。
//!
//! 需要 ast-grep：`URAN_TEST_AST_GREP` 設為 binary 的路徑。沒有設定時略過並印出原因；
//! `URAN_REQUIRE_SINKS_TESTS=1` (CI) 時改為失敗，不會默默略過。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn runtime() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/agent/sinks")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sinks")
}

fn ast_grep() -> Option<PathBuf> {
    match std::env::var_os("URAN_TEST_AST_GREP").map(PathBuf::from) {
        Some(p) if p.is_file() => Some(p),
        other => {
            let msg = format!("URAN_TEST_AST_GREP is not set to an ast-grep binary ({other:?})");
            if std::env::var("URAN_REQUIRE_SINKS_TESTS").as_deref() == Ok("1") {
                panic!("{msg}");
            }
            eprintln!("skipping uran-sinks test: {msg}");
            None
        }
    }
}

fn sinks(dir: &Path, args: &[&str]) -> Option<Output> {
    let sg = ast_grep()?;
    Some(
        Command::new("bash")
            .arg(runtime().join("uran-sinks"))
            .args(args)
            .current_dir(dir)
            .env("URAN_SINKS_CONFIG", runtime().join("sgconfig.yml"))
            .env("URAN_SINKS_AST_GREP", sg)
            .output()
            .unwrap(),
    )
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// fixture 複製到新的 git repo (已 commit)
fn repo(langs: &[&str]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    for l in langs {
        let to = t.path().join(l);
        fs::create_dir_all(&to).unwrap();
        for e in fs::read_dir(fixtures().join(l)).unwrap() {
            let e = e.unwrap();
            fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
    git(t.path(), &["init", "-q", "-b", "main"]);
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "--allow-empty", "-m", "base"]);
    t
}

/// 每種語言、每個類別的規則：符合的行都列出，排除的寫法 (regex.exec、箭頭函式的 setTimeout、
/// 參數化的 SQL、safe_load、TypeNameHandling.None) 不列出
#[test]
fn every_rule_matches_and_excludes() {
    let t = repo(&["ts", "py", "cs"]);
    let Some(o) = sinks(t.path(), &[]) else { return };
    let out = stdout(&o);
    let expected = "\
uran-sinks: eval 12, process 11, http 12, net 0, file 8, deserialize 6, sql 7, xss 0, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 0
[eval] cs/All.cs:4  var r = await CSharpScript.EvaluateAsync(code);
[eval] cs/All.cs:5  var asm = Assembly.LoadFrom(path);
[eval] cs/All.cs:6  var o = Activator.CreateInstance(t);
[process] cs/All.cs:7  Process.Start(\"cmd\", code);
[process] cs/All.cs:8  var psi = new ProcessStartInfo { FileName = code };
[http] cs/All.cs:9  var c = new HttpClient();
[http] cs/All.cs:10  var w = new System.Net.WebClient();
[http] cs/All.cs:11  var req = WebRequest.Create(path);
[http] cs/All.cs:12  var h = factory.CreateClient(\"x\");
[file] cs/All.cs:13  var t1 = File.ReadAllText(path);
[file] cs/All.cs:14  using var fs = new FileStream(path, FileMode.Open);
[file] cs/All.cs:15  File.WriteAllText(path, code);
[deserialize] cs/All.cs:16  var bf = new BinaryFormatter();
[deserialize] cs/All.cs:17  var s = new JsonSerializerSettings { TypeNameHandling = TypeNameHandling.All };
[sql] cs/All.cs:19  ctx.Users.FromSqlRaw(\"SELECT * FROM u WHERE id = \" + id);
[sql] cs/All.cs:20  var cmd = new SqlCommand($\"SELECT * FROM u WHERE id = {id}\", conn);
[process] py/all.py:2  from subprocess import Popen as P
[eval] py/all.py:4  eval(code)
[eval] py/all.py:5  exec(code)
[eval] py/all.py:6  compile(src, \"f\", \"exec\")
[eval] py/all.py:8  __import__(name)
[process] py/all.py:9  subprocess.run(cmd, shell=True)
[process] py/all.py:10  os.system(cmd)
[process] py/all.py:11  os.execvp(\"ls\", [\"ls\"])
[process] py/all.py:12  Popen(cmd)
[http] py/all.py:13  requests.get(url)
[http] py/all.py:14  httpx.Client()
[http] py/all.py:15  urlopen(url)
[file] py/all.py:16  f = open(path)
[file] py/all.py:17  data = p.read_text()
[deserialize] py/all.py:18  obj = pickle.loads(blob)
[deserialize] py/all.py:19  cfg = yaml.load(doc)
[sql] py/all.py:21  cur.execute(f\"SELECT * FROM t WHERE id = {i}\")
[sql] py/all.py:22  cur.execute(\"SELECT * FROM t WHERE id = %s\" % i)
[sql] py/all.py:23  cur.execute(\"SELECT * FROM t WHERE id = {}\".format(i))
[process] ts/all.ts:1  import { exec as run } from \"child_process\";
[http] ts/all.ts:2  import axios from \"axios\";
[eval] ts/all.ts:4  const vm = require(\"vm\");
[eval] ts/all.ts:5  eval(userCode);
[eval] ts/all.ts:6  const f = new Function(\"a\", body);
[eval] ts/all.ts:7  setTimeout(\"alert(1)\", 10);
[eval] ts/all.ts:9  vm.runInNewContext(src);
[process] ts/all.ts:11  exec(cmd);
[process] ts/all.ts:13  cp.exec(\"ls\");
[process] ts/all.ts:14  child_process.spawnSync(\"ls\");
[http] ts/all.ts:15  fetch(req.query.url);
[http] ts/all.ts:16  axios.get(u);
[http] ts/all.ts:17  https.request(opts);
[http] ts/all.ts:18  const x = new XMLHttpRequest();
[file] ts/all.ts:19  fs.readFileSync(p);
[file] ts/all.ts:20  fs.promises.open(p);
[file] ts/all.ts:21  readFile(p, cb);
[deserialize] ts/all.ts:22  yaml.load(doc);
[deserialize] ts/all.ts:23  unserialize(s);
[sql] ts/all.ts:24  db.query(`SELECT * FROM t WHERE id = ${id}`);
[sql] ts/all.ts:25  db.query(\"SELECT * FROM t WHERE id = \" + id);
";
    assert_eq!(out, expected);
}

/// 常見漏洞的類別 (xss、redirect、xml、ldap、regex、proto、crypto、config) 與 file 的寫入：符合的行都列出，
/// 安全的寫法 (textContent、不帶參數的 .html()、參數化查詢、常值 regex、sha256、LocalRedirect、HttpOnly = true 等) 不列出
#[test]
fn vulnerability_rules_match_and_exclude() {
    let t = repo(&["ts-vuln", "cs-vuln"]);
    let Some(o) = sinks(t.path(), &[]) else { return };
    let expected = "\
uran-sinks: eval 4, process 0, http 0, net 2, file 9, deserialize 1, sql 7, xss 16, redirect 9, xml 7, ldap 3, regex 4, proto 3, crypto 9, config 18, memory 0
[xss] cs-vuln/Web.cs:3  var h = Html.Raw(s);
[xss] cs-vuln/Web.cs:4  var hs = new HtmlString(s);
[xss] cs-vuln/Web.cs:5  Response.Write(s);
[xss] cs-vuln/Web.cs:6  var c = Content(s, \"text/html\");
[xss] cs-vuln/Web.cs:7  var m = (MarkupString)s;
[redirect] cs-vuln/Web.cs:8  var r1 = Redirect(url);
[redirect] cs-vuln/Web.cs:9  Response.Redirect(url);
[redirect] cs-vuln/Web.cs:10  var r2 = new RedirectResult(url);
[file] cs-vuln/Web.cs:11  File.WriteAllText(p, s);
[file] cs-vuln/Web.cs:12  System.IO.File.Delete(p);
[file] cs-vuln/Web.cs:13  using var sw = new StreamWriter(p);
[file] cs-vuln/Web.cs:14  ZipFile.ExtractToDirectory(p, dir);
[file] cs-vuln/Web.cs:15  var pf = PhysicalFile(p, \"application/octet-stream\");
[sql] cs-vuln/Web.cs:16  cmd.CommandText = \"SELECT * FROM u WHERE n = '\" + q + \"'\";
[sql] cs-vuln/Web.cs:17  var us = conn.Query<User>($\"SELECT * FROM u WHERE n = '{q}'\");
[sql] cs-vuln/Web.cs:18  var oc = new OleDbCommand(\"SELECT * FROM u WHERE n = '\" + q + \"'\", conn);
[xml] cs-vuln/Web.cs:19  var xs = new XmlReaderSettings { DtdProcessing = DtdProcessing.Parse };
[xml] cs-vuln/Web.cs:20  doc.XmlResolver = new XmlUrlResolver();
[xml] cs-vuln/Web.cs:21  var n = doc?.SelectNodes(\"//user[name='\" + q + \"']\");
[xml] cs-vuln/Web.cs:22  var xt = new XsltSettings(true, true);
[ldap] cs-vuln/Web.cs:23  var ds = new DirectorySearcher(entry);
[ldap] cs-vuln/Web.cs:24  searcher.Filter = $\"(uid={q})\";
[regex] cs-vuln/Web.cs:25  var re = new Regex(pat);
[regex] cs-vuln/Web.cs:26  var ok1 = Regex.IsMatch(s, pat);
[crypto] cs-vuln/Web.cs:27  var md5 = MD5.Create();
[crypto] cs-vuln/Web.cs:28  var sha = new SHA1Managed();
[crypto] cs-vuln/Web.cs:29  aes.Mode = CipherMode.ECB;
[crypto] cs-vuln/Web.cs:30  var rnd = new Random();
[config] cs-vuln/Web.cs:31  handler.ServerCertificateCustomValidationCallback = (a, b, c, d) => true;
[config] cs-vuln/Web.cs:32  var co = new CookieOptions { HttpOnly = false };
[config] cs-vuln/Web.cs:33  o.RequireHttpsMetadata = false;
[config] cs-vuln/Web.cs:34  var tvp = new TokenValidationParameters { ValidateIssuer = false };
[config] cs-vuln/Web.cs:35  policy.AllowAnyOrigin();
[eval] cs-vuln/Web.cs:36  var t = Type.GetType(s);
[deserialize] cs-vuln/Web.cs:37  var j = new JavaScriptSerializer(new SimpleTypeResolver());
[xss] cs-vuln/Web.cs:38  var c3 = this.Content(s, MediaTypeNames.Text.Html);
[xml] cs-vuln/Web.cs:39  xrs.ProhibitDtd = false;
[config] cs-vuln/Web.cs:57  [AllowAnonymous] public void A() {}
[config] cs-vuln/Web.cs:58  [IgnoreAntiforgeryToken] public void B() {}
[config] cs-vuln/Web.cs:60  [ValidateInput(false)] public void D() {}
[xss] ts-vuln/web.tsx:1  el.innerHTML = html;
[xss] ts-vuln/web.tsx:2  el.outerHTML += part;
[xss] ts-vuln/web.tsx:3  el.insertAdjacentHTML(\"beforeend\", s);
[xss] ts-vuln/web.tsx:4  document.write(s);
[xss] ts-vuln/web.tsx:5  $(\"#x\").html(s);
[xss] ts-vuln/web.tsx:6  const v = <div dangerouslySetInnerHTML={{ __html: s }} />;
[xss] ts-vuln/web.tsx:7  res.send(`<p>${name}</p>`);
[xss] ts-vuln/web.tsx:8  this.sanitizer.bypassSecurityTrustHtml(s);
[xss] ts-vuln/web.tsx:9  new Handlebars.SafeString(s);
[xss] ts-vuln/web.tsx:10  frame.srcdoc = s;
[redirect] ts-vuln/web.tsx:11  res.redirect(req.query.next);
[redirect] ts-vuln/web.tsx:12  window.location = url;
[redirect] ts-vuln/web.tsx:13  location.href = url;
[redirect] ts-vuln/web.tsx:14  window.location.replace(url);
[redirect] ts-vuln/web.tsx:15  window.open(url);
[file] ts-vuln/web.tsx:16  fs.writeFileSync(p, data);
[file] ts-vuln/web.tsx:17  res.sendFile(p);
[file] ts-vuln/web.tsx:18  unlink(p, cb);
[sql] ts-vuln/web.tsx:19  users.find({ $where: q });
[sql] ts-vuln/web.tsx:20  users.findOne({ name: req.body.name });
[sql] ts-vuln/web.tsx:21  users.find(req.query);
[sql] ts-vuln/web.tsx:22  db.whereRaw(\"a = \" + b);
[xml] ts-vuln/web.tsx:23  libxml.parseXml(s, { noent: true });
[xml] ts-vuln/web.tsx:24  xpath.select(`//user[name='${n}']`, doc);
[ldap] ts-vuln/web.tsx:25  client.search(base, { filter: `(uid=${u})` });
[regex] ts-vuln/web.tsx:26  new RegExp(input);
[regex] ts-vuln/web.tsx:27  RegExp(`^${p}$`, \"i\");
[proto] ts-vuln/web.tsx:28  _.merge(target, req.body);
[proto] ts-vuln/web.tsx:29  $.extend(true, a, b);
[proto] ts-vuln/web.tsx:30  obj[k1][k2] = v;
[crypto] ts-vuln/web.tsx:31  crypto.createHash(\"md5\");
[crypto] ts-vuln/web.tsx:32  createHash('SHA1');
[crypto] ts-vuln/web.tsx:33  crypto.createCipher(\"aes192\", k);
[crypto] ts-vuln/web.tsx:34  crypto.createCipheriv(\"des-ede3-cbc\", k, iv);
[crypto] ts-vuln/web.tsx:35  const r = Math.random();
[net] ts-vuln/web.tsx:36  tls.connect({ rejectUnauthorized: false });
[config] ts-vuln/web.tsx:36  tls.connect({ rejectUnauthorized: false });
[config] ts-vuln/web.tsx:37  process.env.NODE_TLS_REJECT_UNAUTHORIZED = \"0\";
[config] ts-vuln/web.tsx:38  new BrowserWindow({ webPreferences: { nodeIntegration: true } });
[config] ts-vuln/web.tsx:39  jwt.decode(token);
[config] ts-vuln/web.tsx:40  jwt.verify(t, k, { algorithms: [\"none\"] });
[config] ts-vuln/web.tsx:41  app.use(cors());
[config] ts-vuln/web.tsx:42  app.use(cors({ origin: \"*\" }));
[config] ts-vuln/web.tsx:43  w.postMessage(data, \"*\");
[config] ts-vuln/web.tsx:44  window.addEventListener(\"message\", onMsg);
[config] ts-vuln/web.tsx:45  res.cookie(\"s\", v, { httpOnly: false });
[eval] ts-vuln/web.tsx:46  ejs.render(tpl, data);
[eval] ts-vuln/web.tsx:47  require(name);
[eval] ts-vuln/web.tsx:48  await import(mod);
[file] ts-vuln/web.tsx:49  await rename(src, dst);
[redirect] ts-vuln/web.tsx:50  location.href += \"?next=\" + n;
[net] ts-vuln/web.tsx:69  tls.connect({ rejectUnauthorized: true });
";
    assert_eq!(stdout(&o), expected);
}

/// 繞過寫法：optional chaining、中括號、eval?.()、完整命名空間、跨行，都和一般寫法一樣列出
/// net 類別、動態載入 (ctypes、DllImport、LibraryImport、NativeLibrary) 與 Rust 規則：命中與繞過寫法
/// (`System.Net.Sockets.UdpClient`、`std::process::Command::new`、`net?.createConnection`、`import socket as sk`)
/// 都列出；`db.connect()`、`import os.path`、`new DateTime()`、常值的 `Command::new("ls").arg("-l")`、
/// 全大寫常數的 `.arg("--version")`、`from_utf8` 不列出
#[test]
fn net_dynamic_loading_and_rust_rules() {
    let t = repo(&["net"]);
    let Some(o) = sinks(t.path(), &[]) else { return };
    let expected = "\
uran-sinks: eval 9, process 4, http 0, net 26, file 1, deserialize 0, sql 0, xss 0, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 4
[eval] net/Net.cs:2  [DllImport(\"user32.dll\")] static extern int A();
[eval] net/Net.cs:3  [LibraryImport(\"lib\")] static partial int B();
[net] net/Net.cs:5  var c = new TcpClient(h, p);
[net] net/Net.cs:6  var u = new System.Net.Sockets.UdpClient();
[net] net/Net.cs:7  var w = new ClientWebSocket();
[net] net/Net.cs:8  var m = new SmtpClient(h);
[net] net/Net.cs:9  var a = Dns.GetHostAddresses(h);
[eval] net/Net.cs:10  var l = NativeLibrary.Load(p);
[eval] net/Net.cs:11  NativeLibrary.TryLoad(p, out var x);
[process] net/lib.rs:3  Command::new(c).output();
[process] net/lib.rs:4  std::process::Command::new(\"git\").arg(repo).status();
[process] net/lib.rs:5  Command::new(PROG).args(args).status();
[process] net/lib.rs:6  Command::new(format!(\"{c}\")).spawn();
[memory] net/lib.rs:7  let s = unsafe { std::str::from_utf8_unchecked(b) };
[file] net/lib.rs:8  std::fs::set_permissions(p, perm);
[memory] net/lib.rs:9  let t: u32 = unsafe { std::mem::transmute(x) };
[memory] net/lib.rs:11  unsafe fn g() {}
[memory] net/lib.rs:12  unsafe impl Send for S {}
[net] net/net.py:1  import socket
[net] net/net.py:2  import socket as sk, os
[net] net/net.py:3  from smtplib import SMTP
[eval] net/net.py:4  import ctypes
[eval] net/net.py:5  from ctypes.util import find_library
[net] net/net.py:6  s = socket.socket()
[net] net/net.py:7  socket.create_connection((h, p))
[net] net/net.py:8  asyncio.open_connection(h, p)
[net] net/net.py:9  websockets.connect(u)
[net] net/net.py:10  smtplib.SMTP_SSL(h)
[net] net/net.py:11  ctx.wrap_socket(s)
[net] net/net.py:12  dns.resolver.resolve(n)
[eval] net/net.py:13  ctypes.CDLL(path)
[eval] net/net.py:14  ctypes.cdll.LoadLibrary(path)
[eval] net/net.py:15  CDLL(path)
[net] net/net.ts:1  import net from \"node:net\";
[net] net/net.ts:2  import { createSocket } from \"dgram\";
[net] net/net.ts:3  const ws = require(\"ws\");
[net] net/net.ts:4  const s = new WebSocket(url);
[net] net/net.ts:5  net.connect(port, host);
[net] net/net.ts:6  tls.connect({ host });
[net] net/net.ts:7  dns.lookup(name, cb);
[net] net/net.ts:8  dns.resolveTxt(name, cb);
[net] net/net.ts:9  nodemailer.createTransport(opts);
[net] net/net.ts:10  net?.createConnection(port);
[net] net/net.ts:11  const sk = new net.Socket();
";
    assert_eq!(stdout(&o), expected);
}

#[test]
fn bypass_forms_are_matched() {
    let t = tempfile::tempdir().unwrap();
    fs::write(
        t.path().join("b.ts"),
        "fs?.writeFileSync(p, d);\nel[\"innerHTML\"] = x;\nel?.[\"insertAdjacentHTML\"](\"a\", s);\n\
         res?.redirect(u);\ncrypto.createHash(`MD5`);\nnew  RegExp(\n  input\n);\n_?.merge(a, b);\neval?.(x);\n\
         window?.location.assign(u);\nchild_process?.[\"exec\"](c);\nwindow[\"location\"] = u;\n",
    )
    .unwrap();
    fs::write(
        t.path().join("b.cs"),
        "class A { void M() {\nctx?.Users?.FromSqlRaw(x);\nglobal::System.IO.File.Delete(p);\n\
         var r = new System.Text.RegularExpressions.Regex(p);\nvar m = System.Security.Cryptography.MD5.Create();\n\
         var z = Newtonsoft.Json.TypeNameHandling.All;\nvar h = Html?.Raw(s);\n} }\n",
    )
    .unwrap();
    let Some(o) = sinks(t.path(), &[]) else { return };
    assert_eq!(
        stdout(&o),
        "uran-sinks: eval 1, process 1, http 0, net 0, file 2, deserialize 1, sql 1, xss 3, redirect 3, xml 0, ldap 0, regex 2, proto 1, crypto 2, config 0, memory 0\n\
         [sql] b.cs:2  ctx?.Users?.FromSqlRaw(x);\n\
         [file] b.cs:3  global::System.IO.File.Delete(p);\n\
         [regex] b.cs:4  var r = new System.Text.RegularExpressions.Regex(p);\n\
         [crypto] b.cs:5  var m = System.Security.Cryptography.MD5.Create();\n\
         [deserialize] b.cs:6  var z = Newtonsoft.Json.TypeNameHandling.All;\n\
         [xss] b.cs:7  var h = Html?.Raw(s);\n\
         [file] b.ts:1  fs?.writeFileSync(p, d);\n\
         [xss] b.ts:2  el[\"innerHTML\"] = x;\n\
         [xss] b.ts:3  el?.[\"insertAdjacentHTML\"](\"a\", s);\n\
         [redirect] b.ts:4  res?.redirect(u);\n\
         [crypto] b.ts:5  crypto.createHash(`MD5`);\n\
         [regex] b.ts:6  new  RegExp(\n\
         [proto] b.ts:9  _?.merge(a, b);\n\
         [eval] b.ts:10  eval?.(x);\n\
         [redirect] b.ts:11  window?.location.assign(u);\n\
         [process] b.ts:12  child_process?.[\"exec\"](c);\n\
         [redirect] b.ts:13  window[\"location\"] = u;\n"
    );
}

/// `uran-sinks` 列出的 `[類別] 行號` (單一檔案，不含片段)
fn hits(name: &str, code: &str) -> Option<Vec<String>> {
    let t = tempfile::tempdir().unwrap();
    fs::write(t.path().join(name), code).unwrap();
    let out = stdout(&sinks(t.path(), &[])?);
    Some(
        out.lines()
            .skip(1)
            .map(|l| {
                let (cat, rest) = l.split_once(' ').unwrap();
                let line = rest.strip_prefix(name).unwrap().split("  ").next().unwrap();
                format!("{cat}{line}")
            })
            .collect(),
    )
}

/// C#：泛型呼叫與 `T x = new()` 照常列出；verbatim、raw 字串是常值
#[test]
fn csharp_generics_target_typed_new_and_literals() {
    let code = r#"class A {
HttpClient f = new();
HttpClient? P { get; } = new() { Timeout = t };
HttpClient G() => new();
void M() {
await CSharpScript.EvaluateAsync<int>(code);
db.Database.SqlQueryRaw<Row>(sql);
ProcessStartInfo p = new("x");
SqlCommand cmd = new($"SELECT {x}", conn);
System.Runtime.BinaryFormatter b = new();
Regex r = new(pattern);
new Regex(@"^\d+$" + x);
SqlCommand ok = new("SELECT @id", conn);
Regex ok2 = new(@"^\d+$");
new Regex(@"^\d+$");
new Regex("""a"b""");
Regex.IsMatch(s, @"\d");
Type.GetType(@"A.B");
Foo ok3 = new() { Bar = new() };
Use(new("x"));
}
}
"#;
    let Some(got) = hits("a.cs", code) else { return };
    assert_eq!(
        got,
        [
            "[http]:2",
            "[http]:3",
            "[http]:4",
            "[eval]:6",
            "[sql]:7",
            "[process]:8",
            "[sql]:9",
            "[deserialize]:10",
            "[regex]:11",
            "[regex]:12",
        ]
    );
}

/// Python：import 的別名與敏感名稱、SQLAlchemy 的 text()、config、crypto、xss；安全的寫法不列出
#[test]
fn python_imports_text_and_new_categories() {
    let code = r#"import subprocess as sp, re
import os as o
from os import path, system
from os import *
from pickle import loads as l
from yaml import load
import yaml as y
from requests import get
import urllib.request as r
session.execute(text(f"SELECT {x}"))
session.execute(sa.text("SELECT " + x), {"a": 1})
requests_get(u, verify=False)
s.verify = False
ssl._create_unverified_context()
hashlib.md5(p)
hashlib.new('SHA1')
from hashlib import sha256, md5
mark_safe(x)
import os, yaml, requests
from os import path
from yaml import safe_load
from requests import exceptions
from hashlib import sha256
session.execute(text("SELECT :x"), {"x": x})
f(verify=True)
hashlib.new("sha256")
"#;
    let Some(got) = hits("a.py", code) else { return };
    assert_eq!(
        got,
        [
            "[process]:1",
            "[process]:2",
            "[process]:3",
            "[process]:4",
            "[deserialize]:5",
            "[deserialize]:6",
            "[deserialize]:7",
            "[http]:8",
            "[http]:9",
            "[sql]:10",
            "[sql]:11",
            "[config]:12",
            "[config]:13",
            "[config]:14",
            "[crypto]:15",
            "[crypto]:16",
            "[crypto]:17",
            "[xss]:18",
        ]
    );
}

/// 把檔案塞到超過 ast-grep 的上限 (3 MB 且 20 萬行) 不能讓 sink 無聲消失：沒掃到的檔案列出；--diff 時只列有變更的
#[test]
fn files_too_large_to_scan_are_reported() {
    let t = repo(&[]);
    fs::write(
        t.path().join("big.py"),
        format!("eval(x)\n{}", "# padding padding\n".repeat(210_000)),
    )
    .unwrap();
    fs::write(t.path().join("a.py"), "eval(x)\n").unwrap();
    let skipped = "uran-sinks: not scanned (skipped by ast-grep, e.g. too large): big.py\n";
    let expected = format!("uran-sinks: eval 1\n[eval] a.py:1  eval(x)\n{skipped}");
    let args = ["--category", "eval", "--diff", "HEAD"];
    let Some(o) = sinks(t.path(), &args[..2]) else { return };
    assert_eq!(stdout(&o), expected);
    assert_eq!(stdout(&sinks(t.path(), &args).unwrap()), expected);
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "x"]);
    assert_eq!(stdout(&sinks(t.path(), &args).unwrap()), "uran-sinks: eval 0\n");
}

/// 沒有規則的語言不能看起來像掃描過：最後列出副檔名與檔案數 (不分大小寫)；--diff 只算有變更的，
/// 被 .gitignore 略過的不算；有規則的語言與非程式檔不列
#[test]
fn languages_without_rules_are_reported() {
    let t = repo(&[]);
    let write = |n: &str| {
        let p = t.path().join(n);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x\n").unwrap();
    };
    for n in [
        "a.go",
        "src/b.GO",
        "src/no.ext/go",
        "Main.java",
        "README.md",
        "ok.py",
        "vendor/v.go",
    ] {
        write(n);
    }
    fs::write(t.path().join(".gitignore"), "vendor/\n").unwrap();
    let line = |l: &str| {
        format!("uran-sinks: eval 0\nuran-sinks: no rules for these files (not scanned; review them yourself): {l}\n")
    };
    let run = |args: &[&str]| sinks(t.path(), &[&["--category", "eval"], args].concat());
    let Some(o) = run(&[]) else { return };
    assert_eq!(stdout(&o), line("go 2, java 1"));
    assert_eq!(stdout(&run(&["src"]).unwrap()), line("go 1"));
    assert_eq!(stdout(&run(&["Main.java"]).unwrap()), line("java 1"));
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "x"]);
    assert_eq!(stdout(&run(&["--diff", "HEAD"]).unwrap()), "uran-sinks: eval 0\n");
    write("src/new file.php");
    fs::write(t.path().join("a.go"), "y\n").unwrap();
    assert_eq!(stdout(&run(&["--diff", "HEAD"]).unwrap()), line("go 1, php 1"));
    assert_eq!(stdout(&run(&["--diff", "HEAD", "src"]).unwrap()), line("php 1"));
    // 不在 git repo
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("node_modules")).unwrap();
    fs::write(d.path().join("node_modules/x.c"), "x").unwrap();
    fs::write(d.path().join("x.rb"), "x").unwrap();
    let o = sinks(d.path(), &["--category", "eval"]).unwrap();
    assert_eq!(stdout(&o), line("rb 1"));
}

/// JavaScript 的副檔名也用同一份規則
#[test]
fn javascript_extensions_use_the_same_rules() {
    let t = tempfile::tempdir().unwrap();
    for ext in ["js", "jsx", "mjs", "cjs", "tsx", "mts", "cts"] {
        fs::write(t.path().join(format!("a.{ext}")), "eval(x);\n").unwrap();
    }
    let Some(o) = sinks(t.path(), &["--category", "eval"]) else {
        return;
    };
    assert_eq!(
        stdout(&o),
        "uran-sinks: eval 7\n[eval] a.cjs:1  eval(x);\n[eval] a.cts:1  eval(x);\n[eval] a.js:1  eval(x);\n\
         [eval] a.jsx:1  eval(x);\n[eval] a.mjs:1  eval(x);\n[eval] a.mts:1  eval(x);\n[eval] a.tsx:1  eval(x);\n"
    );
}

/// --category：只列選的類別，依固定順序，重複的只留一個；不認得的類別、選項與多個路徑都拒絕
#[test]
fn category_filter_and_argument_errors() {
    let t = repo(&["py"]);
    let Some(o) = sinks(
        t.path(),
        &["--category", "sql", "--category", "eval", "--category", "sql", "py"],
    ) else {
        return;
    };
    let out = stdout(&o);
    assert!(
        out.starts_with("uran-sinks: eval 4, sql 3\n[eval] py/all.py:4  eval(code)\n"),
        "{out}"
    );
    assert_eq!(out.lines().count(), 8, "{out}");
    for bad in [
        &["--category", "nope"][..],
        &["--category", "EVAL"],
        &["--category"],
        &["--bogus"],
        &["py", "py"],
        &["missing-dir"],
        &["--diff"],
    ] {
        let o = sinks(t.path(), bad).unwrap();
        assert_eq!(o.status.code(), Some(2), "{bad:?}");
        assert!(o.stdout.is_empty(), "{bad:?}");
    }
    // --help：用法與類別印到 stdout，exit code 0
    let o = sinks(t.path(), &["--help"]).unwrap();
    assert!(
        stdout(&o).contains("categories: eval process http net file deserialize sql xss"),
        "{o:?}"
    );
}

/// 以 - 開頭的路徑與 ref 不會被當成 git、ast-grep 的選項 (例如 --output 寫檔)
#[test]
fn option_injection_is_refused() {
    if ast_grep().is_none() {
        return;
    }
    let t = repo(&["py"]);
    fs::create_dir(t.path().join("-c")).unwrap();
    for args in [
        &["--", "py"][..],
        &["-c"],
        &["--diff", "--output=/tmp/uran-sinks-pwned", "py"],
        &["--diff", "-p"],
        &["--diff", ""],
        &["--diff", "no-such-ref"],
    ] {
        let o = sinks(t.path(), args).unwrap();
        assert_eq!(o.status.code(), Some(2), "{args:?}");
    }
    assert!(!Path::new("/tmp/uran-sinks-pwned").exists());
}

/// --diff：只列新增或修改的行，包括還沒 commit 的修改與新檔案；刪除的行與沒改的行不列；
/// 跨多行的呼叫只要有一行被改就列出
#[test]
fn diff_lists_only_changed_lines() {
    let t = repo(&["py"]);
    let p = t.path().join("py/all.py");
    let mut text = fs::read_to_string(&p).unwrap();
    text = text.replace("eval(code)\n", "eval(code2)\n");
    text = text.replace("os.system(cmd)\n", "");
    text.push_str("requests.post(\n    url,\n    data=x,\n)\n");
    fs::write(&p, text).unwrap();
    fs::write(t.path().join("py/new.py"), "import pickle\npickle.load(f)\n").unwrap();
    let Some(o) = sinks(t.path(), &["--diff", "HEAD"]) else {
        return;
    };
    assert_eq!(
        stdout(&o),
        "uran-sinks: eval 1, process 0, http 1, net 0, file 0, deserialize 1, sql 0, xss 0, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 0\n\
         [eval] py/all.py:4  eval(code2)\n\
         [http] py/all.py:25  requests.post(\n\
         [deserialize] py/new.py:2  pickle.load(f)\n"
    );
    // 已 commit 的修改：和更早的 ref 比較
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "change"]);
    let o = sinks(t.path(), &["--diff", "HEAD~1", "py/new.py"]).unwrap();
    assert_eq!(
        stdout(&o),
        "uran-sinks: eval 0, process 0, http 0, net 0, file 0, deserialize 1, sql 0, xss 0, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 0\n\
         [deserialize] py/new.py:2  pickle.load(f)\n"
    );
    let o = sinks(t.path(), &["--diff", "HEAD"]).unwrap();
    assert_eq!(
        stdout(&o),
        "uran-sinks: eval 0, process 0, http 0, net 0, file 0, deserialize 0, sql 0, xss 0, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 0\n"
    );
}

/// --diff 的檔名繞過：非 ASCII 的檔名照常列出 (已追蹤與新檔案)；含控制字元、引號、反斜線的檔名與絕對路徑拒絕 (不默默漏掉)
#[test]
fn diff_file_names_cannot_hide_sinks() {
    let t = repo(&[]);
    fs::write(t.path().join("中文.py"), "x = 1\n").unwrap();
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "base"]);
    fs::write(t.path().join("中文.py"), "x = 1\neval(x)\n").unwrap();
    fs::write(t.path().join("新 檔.py"), "os.system(c)\n").unwrap();
    let Some(o) = sinks(t.path(), &["--diff", "HEAD"]) else {
        return;
    };
    assert_eq!(
        stdout(&o),
        "uran-sinks: eval 1, process 1, http 0, net 0, file 0, deserialize 0, sql 0, xss 0, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 0\n\
         [eval] 中文.py:2  eval(x)\n\
         [process] 新 檔.py:1  os.system(c)\n"
    );
    for name in ["a\tb.py", "a\nb.py", "a\"b.py", "a\\b.py", "a\u{1b}b.py"] {
        let d = repo(&[]);
        fs::write(d.path().join(name), "eval(x)\n").unwrap();
        let o = sinks(d.path(), &["--diff", "HEAD"]).unwrap();
        assert_eq!(o.status.code(), Some(2), "{name:?}");
        assert!(o.stdout.is_empty(), "{name:?}");
        // 已追蹤後修改也一樣
        git(d.path(), &["add", "-A"]);
        git(d.path(), &["commit", "-q", "-m", "x"]);
        fs::write(d.path().join(name), "eval(y)\n").unwrap();
        assert_eq!(
            sinks(d.path(), &["--diff", "HEAD"]).unwrap().status.code(),
            Some(2),
            "{name:?}"
        );
        // 不用 --diff 時照常掃描
        assert_eq!(sinks(d.path(), &[]).unwrap().status.code(), Some(0), "{name:?}");
    }
    let abs = t.path().display().to_string();
    let o = sinks(t.path(), &["--diff", "HEAD", &abs]).unwrap();
    assert_eq!(o.status.code(), Some(2));
}

/// --diff 的內容繞過：新增的 `++ i;` (diff 中是 `+++ i;`)、像檔頭與 hunk 的行不會讓後面的變更記到別的檔案；
/// 已追蹤而檔名含空白的檔案、`diff.noprefix` 的設定照常列出
#[test]
fn diff_content_cannot_hide_sinks() {
    let t = repo(&[]);
    let base: String = (0..30).map(|i| format!("a({i});\n")).collect();
    for f in ["x.ts", "x y.ts"] {
        fs::write(t.path().join(f), &base).unwrap();
    }
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "base"]);
    let text = base
        .replace("a(5);\n", "++ i;\n++ b/other.ts;\n@@ -1 +1 @@\ndiff --git a/o b/o\n")
        .replace("a(20);\n", "eval(x);\n");
    for f in ["x.ts", "x y.ts"] {
        fs::write(t.path().join(f), &text).unwrap();
    }
    for noprefix in ["false", "true"] {
        git(t.path(), &["config", "diff.noprefix", noprefix]);
        let Some(o) = sinks(t.path(), &["--diff", "HEAD", "--category", "eval"]) else {
            return;
        };
        assert_eq!(
            stdout(&o),
            "uran-sinks: eval 2\n[eval] x y.ts:24  eval(x);\n[eval] x.ts:24  eval(x);\n",
            "noprefix = {noprefix}"
        );
    }
}

/// repo 的內容不能讓結果消失：`ast-grep-ignore` 註解、`.ignore`、. 開頭的檔案、已追蹤卻列在 .gitignore 的檔案、
/// 不是 UTF-8 的檔案；沒有追蹤的忽略檔照舊略過
#[test]
fn repo_content_cannot_hide_sinks() {
    let t = repo(&[]);
    let write = |f: &str, data: &[u8]| {
        let p = t.path().join(f);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    };
    write("top.js", b"// ast-grep-ignore\n\neval(a);\n");
    write(
        "src/line.js",
        b"// ast-grep-ignore\neval(a);\neval(b); // ast-grep-ignore\n/* ast-grep-ignore: eval-tsx */\neval(\"ast-grep-ignore\");\n",
    );
    write("src/.hidden/x.js", b"eval(a);\n");
    write("src/latin.js", b"// caf\xe9\neval(a);\n");
    let utf16: Vec<u8> = "\u{feff}\neval(a);\n"
        .encode_utf16()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    write("src/utf16.js", &utf16);
    write("src/tracked.js", b"// ast-grep-ignore\neval(a);\n");
    write(".ignore", b"src/\n");
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "x"]);
    write(".gitignore", b"src/tracked.js\nsrc/untracked.js\n");
    write("src/untracked.js", b"eval(a);\n");
    let Some(o) = sinks(t.path(), &["--category", "eval"]) else {
        return;
    };
    let expected = "uran-sinks: eval 8\n\
        [eval] src/.hidden/x.js:1  eval(a);\n\
        [eval] src/latin.js:2  eval(a);\n\
        [eval] src/line.js:2  eval(a);\n\
        [eval] src/line.js:3  eval(b); // ast-grep-ignore\n\
        [eval] src/line.js:5  eval(\"ast-grep-ignore\");\n\
        [eval] src/tracked.js:2  eval(a);\n\
        [eval] src/utf16.js:2  eval(a);\n\
        [eval] top.js:3  eval(a);\n";
    assert_eq!(stdout(&o), expected);
    let o = sinks(t.path(), &["--category", "eval", "--diff", "HEAD~1"]).unwrap();
    assert_eq!(stdout(&o), expected);
    let o = sinks(t.path(), &["--category", "eval", "src/line.js"]).unwrap();
    assert!(stdout(&o).starts_with("uran-sinks: eval 3\n"));
}

/// --diff：repo 的 .gitattributes (`-diff`、`binary`) 不能讓變更消失
#[test]
fn gitattributes_cannot_hide_changes() {
    for attr in ["*.js -diff\n", "* binary\n"] {
        let t = repo(&[]);
        fs::write(t.path().join("a.js"), "a();\n").unwrap();
        git(t.path(), &["add", "-A"]);
        git(t.path(), &["commit", "-q", "-m", "x"]);
        fs::write(t.path().join(".gitattributes"), attr).unwrap();
        fs::write(t.path().join("a.js"), "a();\neval(x);\n").unwrap();
        let Some(o) = sinks(t.path(), &["--category", "eval", "--diff", "HEAD"]) else {
            return;
        };
        assert_eq!(stdout(&o), "uran-sinks: eval 1\n[eval] a.js:2  eval(x);\n", "{attr}");
    }
}

/// --diff 和分歧點比：基準分支之後的變更不算；路徑先正規化，目錄以外的拒絕
#[test]
fn diff_uses_the_merge_base_and_normalized_paths() {
    let t = repo(&[]);
    fs::create_dir(t.path().join("sub")).unwrap();
    fs::write(t.path().join("old.js"), "eval(old);\n").unwrap();
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "x"]);
    git(t.path(), &["checkout", "-q", "-b", "f"]);
    fs::write(t.path().join("sub/new.js"), "eval(x);\n").unwrap();
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-q", "-m", "f"]);
    git(t.path(), &["checkout", "-q", "main"]);
    git(t.path(), &["rm", "-q", "old.js"]);
    git(t.path(), &["commit", "-q", "-m", "main"]);
    git(t.path(), &["checkout", "-q", "f"]);
    for path in [".", "sub/..", "sub//", "./sub/../sub/new.js"] {
        let Some(o) = sinks(t.path(), &["--category", "eval", "--diff", "main", path]) else {
            return;
        };
        assert_eq!(
            stdout(&o),
            "uran-sinks: eval 1\n[eval] sub/new.js:1  eval(x);\n",
            "{path}"
        );
    }
    for path in ["..", "../other", "../../"] {
        let o = sinks(&t.path().join("sub"), &["--diff", "main", path]).unwrap();
        assert_eq!(o.status.code(), Some(2), "{path}");
        assert!(o.stdout.is_empty(), "{path}");
    }
}

/// --diff 的檔案很多 (超過單一參數 128 KiB 的上限) 時照常列出
#[test]
fn diff_handles_many_files() {
    let t = repo(&[]);
    for i in 0..3000 {
        fs::write(t.path().join(format!("a-long-file-name-number-{i:06}.txt")), "x\n").unwrap();
    }
    fs::write(t.path().join("a.py"), "eval(x)\n").unwrap();
    let Some(o) = sinks(t.path(), &["--diff", "HEAD", "--category", "eval"]) else {
        return;
    };
    assert_eq!(stdout(&o), "uran-sinks: eval 1\n[eval] a.py:1  eval(x)\n");
}

/// ast-grep 失敗 (找不到、非 0 結束) 時 exit code 2，不印出全是 0 的數量
#[test]
fn ast_grep_failure_fails_closed() {
    if ast_grep().is_none() {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    fs::write(t.path().join("a.py"), "eval(x)\n").unwrap();
    for bin in ["/nonexistent/ast-grep", "false"] {
        let o = Command::new("bash")
            .arg(runtime().join("uran-sinks"))
            .current_dir(t.path())
            .env("URAN_SINKS_CONFIG", runtime().join("sgconfig.yml"))
            .env("URAN_SINKS_AST_GREP", bin)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2), "{bin}");
        assert!(o.stdout.is_empty(), "{bin}");
    }
}

/// --diff 需要 git repo
#[test]
fn diff_outside_git_fails() {
    let t = tempfile::tempdir().unwrap();
    fs::write(t.path().join("a.py"), "eval(x)\n").unwrap();
    let Some(o) = sinks(t.path(), &["--diff", "HEAD"]) else {
        return;
    };
    assert_eq!(o.status.code(), Some(2));
}

/// repo 內的 sgconfig.yml 與規則不會被讀取；.gitignore 的檔案略過
#[test]
fn repo_rules_and_ignored_files_are_not_used() {
    let t = repo(&[]);
    fs::create_dir(t.path().join("rules")).unwrap();
    fs::write(t.path().join("sgconfig.yml"), "ruleDirs: [rules]\n").unwrap();
    fs::write(
        t.path().join("rules/all.yml"),
        "id: eval-everything\nlanguage: Python\nrule: { kind: identifier }\n",
    )
    .unwrap();
    fs::write(t.path().join("ok.py"), "x = 1\n").unwrap();
    fs::write(t.path().join(".gitignore"), "ignored.py\n").unwrap();
    fs::write(t.path().join("ignored.py"), "eval(x)\n").unwrap();
    let Some(o) = sinks(t.path(), &[]) else { return };
    assert_eq!(
        stdout(&o),
        "uran-sinks: eval 0, process 0, http 0, net 0, file 0, deserialize 0, sql 0, xss 0, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 0\n"
    );
}

/// 檔名與程式碼中的控制字元 (含跳脫序列) 換成 U+FFFD；程式碼最多 120 字元；超過 500 筆只列前 500 筆
#[test]
fn output_is_sanitized_and_capped() {
    let t = tempfile::tempdir().unwrap();
    let long = format!("eval(\"{}\")\n", "a".repeat(200));
    fs::write(t.path().join("long.py"), &long).unwrap();
    fs::write(t.path().join("esc\u{1b}[31m.py"), "eval(\"\u{1b}]0;title\u{7}\")\n").unwrap();
    let Some(o) = sinks(t.path(), &[]) else { return };
    let out = stdout(&o);
    assert!(
        out.contains("[eval] esc\u{fffd}[31m.py:1  eval(\"\u{fffd}]0;title\u{fffd}\")\n"),
        "{out}"
    );
    let line = out.lines().find(|l| l.contains("long.py")).unwrap();
    assert_eq!(line, format!("[eval] long.py:1  {}", &long[..120]));
    assert!(!out.contains('\u{1b}'));

    let many = tempfile::tempdir().unwrap();
    fs::write(many.path().join("m.py"), "eval(x)\n".repeat(503)).unwrap();
    let o = sinks(many.path(), &["--category", "eval"]).unwrap();
    let out = stdout(&o);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "uran-sinks: eval 503");
    assert_eq!(lines.len(), 1 + 500 + 1);
    assert_eq!(lines[500], "[eval] m.py:500  eval(x)");
    assert_eq!(lines[501], "uran-sinks: 3 more not shown");
}
