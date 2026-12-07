using System.Diagnostics;
class A {
  async void M(string code, string path, string id) {
    var r = await CSharpScript.EvaluateAsync(code);
    var asm = Assembly.LoadFrom(path);
    var o = Activator.CreateInstance(t);
    Process.Start("cmd", code);
    var psi = new ProcessStartInfo { FileName = code };
    var c = new HttpClient();
    var w = new System.Net.WebClient();
    var req = WebRequest.Create(path);
    var h = factory.CreateClient("x");
    var t1 = File.ReadAllText(path);
    using var fs = new FileStream(path, FileMode.Open);
    File.WriteAllText(path, code);
    var bf = new BinaryFormatter();
    var s = new JsonSerializerSettings { TypeNameHandling = TypeNameHandling.All };
    var n = new JsonSerializerSettings { TypeNameHandling = TypeNameHandling.None };
    ctx.Users.FromSqlRaw("SELECT * FROM u WHERE id = " + id);
    var cmd = new SqlCommand($"SELECT * FROM u WHERE id = {id}", conn);
    var cmd2 = new SqlCommand("SELECT * FROM u WHERE id = @id", conn);
  }
}
