use std::process::Command;
fn f(c: &str, repo: &str, args: &[String]) {
    Command::new(c).output();
    std::process::Command::new("git").arg(repo).status();
    Command::new(PROG).args(args).status();
    Command::new(format!("{c}")).spawn();
    let s = unsafe { std::str::from_utf8_unchecked(b) };
    std::fs::set_permissions(p, perm);
    let t: u32 = unsafe { std::mem::transmute(x) };
}
unsafe fn g() {}
unsafe impl Send for S {}
fn excluded() {
    Command::new("ls").arg("-l").status();
    Command::new(PROG).arg("--version").status();
    let s = std::str::from_utf8(b);
}
