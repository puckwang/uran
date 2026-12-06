class W {
  void M(string s, string url, string q, string p, string pat, string dir) {
    var h = Html.Raw(s);
    var hs = new HtmlString(s);
    Response.Write(s);
    var c = Content(s, "text/html");
    var m = (MarkupString)s;
    var r1 = Redirect(url);
    Response.Redirect(url);
    var r2 = new RedirectResult(url);
    File.WriteAllText(p, s);
    System.IO.File.Delete(p);
    using var sw = new StreamWriter(p);
    ZipFile.ExtractToDirectory(p, dir);
    var pf = PhysicalFile(p, "application/octet-stream");
    cmd.CommandText = "SELECT * FROM u WHERE n = '" + q + "'";
    var us = conn.Query<User>($"SELECT * FROM u WHERE n = '{q}'");
    var oc = new OleDbCommand("SELECT * FROM u WHERE n = '" + q + "'", conn);
    var xs = new XmlReaderSettings { DtdProcessing = DtdProcessing.Parse };
    doc.XmlResolver = new XmlUrlResolver();
    var n = doc?.SelectNodes("//user[name='" + q + "']");
    var xt = new XsltSettings(true, true);
    var ds = new DirectorySearcher(entry);
    searcher.Filter = $"(uid={q})";
    var re = new Regex(pat);
    var ok1 = Regex.IsMatch(s, pat);
    var md5 = MD5.Create();
    var sha = new SHA1Managed();
    aes.Mode = CipherMode.ECB;
    var rnd = new Random();
    handler.ServerCertificateCustomValidationCallback = (a, b, c, d) => true;
    var co = new CookieOptions { HttpOnly = false };
    o.RequireHttpsMetadata = false;
    var tvp = new TokenValidationParameters { ValidateIssuer = false };
    policy.AllowAnyOrigin();
    var t = Type.GetType(s);
    var j = new JavaScriptSerializer(new SimpleTypeResolver());
    var c3 = this.Content(s, MediaTypeNames.Text.Html);
    xrs.ProhibitDtd = false;
    var safe = LocalRedirect(url);
    var act = RedirectToAction("Index");
    var c2 = Content(s);
    var co2 = new CookieOptions { HttpOnly = true };
    cmd.CommandText = "SELECT * FROM u WHERE n = @n";
    var us2 = conn.Query<User>("SELECT * FROM u WHERE n = @n", new { n = q });
    var n2 = doc.SelectNodes("//user");
    var re2 = new Regex("^a+$");
    var ok2 = Regex.IsMatch(s, "^a+$");
    var sha2 = SHA256.Create();
    aes.Mode = CipherMode.CBC;
    var t2 = Type.GetType("System.String");
    var xs2 = new XmlReaderSettings { DtdProcessing = DtdProcessing.Prohibit };
    var xt2 = new XsltSettings(false, false);
    xrs.ProhibitDtd = true;
    xslt.EnableScript = false;
  }
  [AllowAnonymous] public void A() {}
  [IgnoreAntiforgeryToken] public void B() {}
  [Authorize] public void C() {}
  [ValidateInput(false)] public void D() {}
  [ValidateInput(true)] public void E() {}
}
