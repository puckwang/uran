//! 兩台主機的記憶檔合併 (`docs/hosts.md`「記憶」)：以上次兩邊相同的內容為基準，看各改了哪幾行。純計算，不讀寫檔案。

use crate::memory::FOLDER;

/// Claude Code 的記憶索引：一行一項，兩邊各加的都留
const INDEX: &str = "memory/MEMORY.md";
/// 核准過的檢討：一行一則，沒有順序
pub const LESSONS: &str = "lessons";
/// 兩段不同的行數相乘超過這個時不逐行比對，整段視為不同 (記憶體約 16 MB)
const MAX_CELLS: usize = 4_000_000;

type Lines = Vec<String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// 兩邊最後都是這樣
    Same(Lines),
    /// 只有那一台改了
    Fresh { old: Lines, new: Lines },
    /// 兩台都改了同一段
    Clash { base: Lines, here: Lines, there: Lines },
}

/// 一個檔案合併的結果。`None` 的內容為沒有這個檔案
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged(pub Vec<Part>);

/// 以 `\n` 分開；結尾的換行是最後一個空字串，接回去時一字不差。沒有檔案是零行
fn split(t: Option<&str>) -> Lines {
    t.map(|t| t.split('\n').map(str::to_string).collect())
        .unwrap_or_default()
}

fn join(l: &[String]) -> Option<String> {
    (!l.is_empty()).then(|| l.join("\n"))
}

/// `a` 的每一行對到 `b` 的哪一行 (最長共同子序列)
fn align(a: &[String], b: &[String]) -> Vec<Option<usize>> {
    let mut out = vec![None; a.len()];
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let most = a.len().min(b.len()) - head;
    let tail = (1..=most).take_while(|n| a[a.len() - n] == b[b.len() - n]).count();
    for (i, o) in out.iter_mut().enumerate().take(head) {
        *o = Some(i);
    }
    for n in 1..=tail {
        out[a.len() - n] = Some(b.len() - n);
    }
    let (x, y) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    if x.len().saturating_mul(y.len()) > MAX_CELLS {
        return out;
    }
    let w = y.len() + 1;
    let mut t = vec![0u32; (x.len() + 1) * w];
    for i in (0..x.len()).rev() {
        for j in (0..y.len()).rev() {
            t[i * w + j] = if x[i] == y[j] {
                t[(i + 1) * w + j + 1] + 1
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i] == y[j] {
            out[head + i] = Some(head + j);
            i += 1;
            j += 1;
        } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// 一段的三方比較
fn part(base: &[String], here: &[String], there: &[String], union: bool) -> Option<Part> {
    if base.is_empty() && here.is_empty() && there.is_empty() {
        return None;
    }
    Some(if here == there || there == base {
        Part::Same(here.to_vec())
    } else if here == base {
        Part::Fresh {
            old: here.to_vec(),
            new: there.to_vec(),
        }
    } else if union {
        // 結尾的換行不算一行：加在它前面
        let added: Vec<_> = there
            .iter()
            .filter(|l| !l.is_empty() && !base.contains(l) && !here.contains(l))
            .cloned()
            .collect();
        if added.is_empty() {
            return Some(Part::Same(here.to_vec()));
        }
        let mut new = here.to_vec();
        let end = new.last().is_some_and(String::is_empty).then(|| new.pop()).flatten();
        new.extend(added);
        new.extend(end);
        Part::Fresh {
            old: here.to_vec(),
            new,
        }
    } else {
        Part::Clash {
            base: base.to_vec(),
            here: here.to_vec(),
            there: there.to_vec(),
        }
    })
}

/// 合併 `name`
pub fn merge(name: &str, base: Option<&str>, here: Option<&str>, there: Option<&str>) -> Merged {
    let (b, h, t) = (split(base), split(here), split(there));
    if name == LESSONS {
        return lessons(&b, &h, &t);
    }
    // 一邊刪、一邊改：留下改過的
    if base.is_some() && here != base && there != base {
        if here.is_none() && there.is_some() {
            return Merged(vec![Part::Fresh { old: h, new: t }]);
        }
        if there.is_none() {
            return Merged(if here.is_some() { vec![Part::Same(h)] } else { vec![] });
        }
    }
    let union = name == INDEX;
    let (ah, at) = (align(&b, &h), align(&b, &t));
    let (mut parts, mut same): (Vec<Part>, Lines) = (Vec::new(), Vec::new());
    let (mut i, mut j, mut k) = (0, 0, 0);
    for x in 0..=b.len() {
        let (y, z) = if x == b.len() {
            (h.len(), t.len())
        } else {
            match (ah[x], at[x]) {
                (Some(y), Some(z)) => (y, z),
                _ => continue,
            }
        };
        match part(&b[i..x], &h[j..y], &t[k..z], union) {
            Some(Part::Same(l)) => same.extend(l),
            Some(p) => {
                if !same.is_empty() {
                    parts.push(Part::Same(std::mem::take(&mut same)));
                }
                parts.push(p);
            }
            None => {}
        }
        if x < b.len() {
            same.push(b[x].clone());
            (i, j, k) = (x + 1, y + 1, z + 1);
        }
    }
    if !same.is_empty() {
        parts.push(Part::Same(same));
    }
    Merged(parts)
}

/// 檢討：各自加了、移除了哪幾則
fn lessons(b: &[String], h: &[String], t: &[String]) -> Merged {
    let kept = h.iter().filter(|l| t.contains(l) || !b.contains(l));
    let mut parts = vec![Part::Same(kept.cloned().collect())];
    for l in h.iter().filter(|l| !t.contains(l) && b.contains(l)) {
        parts.push(Part::Fresh {
            old: vec![l.clone()],
            new: vec![],
        });
    }
    for l in t.iter().filter(|l| !h.contains(l) && !b.contains(l)) {
        parts.push(Part::Fresh {
            old: vec![],
            new: vec![l.clone()],
        });
    }
    parts.retain(|p| *p != Part::Same(vec![]));
    Merged(parts)
}

impl Merged {
    fn build(&self, f: impl Fn(&Part) -> &Lines) -> Option<String> {
        join(&self.0.iter().flat_map(f).cloned().collect::<Vec<_>>())
    }

    /// 收下之後這台的內容；`theirs`：兩台都改的用那一台的
    pub fn accepted(&self, theirs: bool) -> Option<String> {
        self.build(|p| match p {
            Part::Same(l) | Part::Fresh { new: l, .. } => l,
            Part::Clash { here, there, .. } => {
                if theirs {
                    there
                } else {
                    here
                }
            }
        })
    }

    /// 那一台該有的：這台改的都過去，它自己改的先留著
    pub fn there(&self) -> Option<String> {
        self.accepted(true)
    }

    /// 那一台寫好之後，下次比較的基準
    pub fn base(&self) -> Option<String> {
        self.build(|p| match p {
            Part::Same(l) | Part::Fresh { old: l, .. } | Part::Clash { base: l, .. } => l,
        })
    }

    /// 沒有要你決定的
    pub fn settled(&self) -> bool {
        self.0.iter().all(|p| matches!(p, Part::Same(_)))
    }

    pub fn clashes(&self) -> bool {
        self.0.iter().any(|p| matches!(p, Part::Clash { .. }))
    }

    /// 那一台改了什麼：不收之後，改的內容不同才再問
    pub fn change(&self) -> String {
        let mut text = String::new();
        for p in &self.0 {
            let (a, b) = match p {
                Part::Same(_) => continue,
                Part::Fresh { old, new } => (old, new),
                Part::Clash { base, there, .. } => (base, there),
            };
            for (mark, l) in a.iter().map(|l| ('-', l)).chain(b.iter().map(|l| ('+', l))) {
                text.push(mark);
                text.push_str(l);
                text.push('\n');
            }
            text.push('\n');
        }
        crate::assets::sha256_hex(text.as_bytes())
    }
}

/// 同步的檔案：只對一台成立的 `CLAUDE.local.md` 不送
pub fn synced(name: &str) -> bool {
    name == LESSONS || name == FOLDER || (name.starts_with(crate::memory::NOTES) && crate::memory::valid(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(b: &str, h: &str, t: &str) -> Merged {
        merge(FOLDER, Some(b), Some(h), Some(t))
    }

    #[test]
    fn changes_in_different_places_are_both_kept() {
        let r = m("a\nb\nc\n", "A\nb\nc\n", "a\nb\nc\nd\n");
        assert_eq!(r.accepted(false).unwrap(), "A\nb\nc\nd\n");
        assert_eq!(r.there().unwrap(), "A\nb\nc\nd\n");
        assert_eq!(r.base().unwrap(), "A\nb\nc\n", "d still waits for the user");
        assert!(!r.settled() && !r.clashes());
        assert!(m("a\n", "b\n", "a\n").settled(), "only this side changed");
        assert!(m("a\n", "b\n", "b\n").settled(), "both made the same change");
    }

    #[test]
    fn the_same_place_waits_for_a_choice() {
        let r = m("a\nb\nc", "a\nhere\nc", "a\nthere\nc");
        assert!(r.clashes());
        assert_eq!(r.accepted(false).unwrap(), "a\nhere\nc");
        assert_eq!(r.accepted(true).unwrap(), "a\nthere\nc");
        assert_eq!(r.there().unwrap(), "a\nthere\nc", "each side keeps its own until then");
        assert_eq!(r.base().unwrap(), "a\nb\nc");
        // 第一次同步，兩邊本來就不同
        assert!(merge(FOLDER, None, Some("x"), Some("y")).clashes());
    }

    #[test]
    fn an_edit_wins_over_a_removal() {
        let gone = |h, t| merge(FOLDER, Some("a"), h, t);
        let r = gone(None, Some("a2"));
        assert_eq!((r.accepted(false), r.base()), (Some("a2".into()), None));
        let r = gone(Some("a2"), None);
        assert_eq!((r.there(), r.base()), (Some("a2".into()), Some("a2".into())));
        assert!(r.settled());
        let r = gone(Some("a"), None);
        assert_eq!((r.accepted(false), r.settled()), (None, false), "a removal there waits");
        assert_eq!(gone(None, Some("a")).there(), None);
        assert_eq!(gone(None, None), Merged(vec![]));
        assert_eq!(merge(FOLDER, None, Some(""), None).there(), Some(String::new()));
    }

    #[test]
    fn index_lines_from_both_sides_are_kept() {
        let r = merge(
            INDEX,
            Some("# i\n- a\n"),
            Some("# i\n- a\n- h\n"),
            Some("# i\n- a\n- t\n"),
        );
        assert_eq!(r.accepted(false).unwrap(), "# i\n- a\n- h\n- t\n");
        let r = merge(INDEX, None, Some("- h\n- x\n"), Some("- x\n- t\n"));
        assert_eq!(r.accepted(false).unwrap(), "- h\n- x\n- t\n");
        assert!(!r.clashes());
    }

    #[test]
    fn lessons_have_no_order() {
        let l = |b, h, t| merge(LESSONS, Some(b), Some(h), Some(t));
        assert!(l("a\nb", "a\nb", "b\na").settled());
        let r = l("a\nb", "a\nb\nh", "b\nt");
        assert_eq!(r.accepted(false).unwrap(), "b\nh\nt");
        assert_eq!(r.0.len(), 3);
        // 這台移除的，那一台也移除，不必問
        let r = l("a\nb", "a", "a\nb");
        assert_eq!((r.settled(), r.there().unwrap().as_str()), (true, "a"));
    }

    /// 送過去之後再比一次：要你決定的還是同樣那些，兩台不會來回改
    #[test]
    fn merging_again_changes_nothing() {
        let mut seed = 7u64;
        let mut roll = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut changed = 0;
        for name in [FOLDER, INDEX, LESSONS] {
            for round in 0..3000 {
                let mut text = |from: Option<&[String]>| -> Lines {
                    let mut l: Lines = match from {
                        Some(f) => f.to_vec(),
                        None => (0..roll(6)).map(|i| format!("l{i}")).collect(),
                    };
                    for _ in 0..roll(3) {
                        let at = roll(l.len() as u64 + 1) as usize;
                        match roll(3) {
                            0 if at < l.len() => drop(l.remove(at)),
                            1 if at < l.len() => l[at] = format!("n{}", roll(5)),
                            _ => l.insert(at, format!("n{}", roll(5))),
                        }
                    }
                    l
                };
                let b = text(None);
                let (h, t) = (text(Some(&b)), text(Some(&b)));
                if name == LESSONS
                    && [&b, &h, &t]
                        .iter()
                        .any(|l| (1..l.len()).any(|i| l[..i].contains(&l[i])))
                {
                    continue;
                }
                let (b, h, t) = (join(&b), join(&h), join(&t));
                let one = merge(name, b.as_deref(), h.as_deref(), t.as_deref());
                // 重複的行可能換一種對法，但很快就停下來，不會每次多一行
                let mut last = one.clone();
                let mut same = false;
                for _ in 0..3 {
                    let next = merge(name, last.base().as_deref(), h.as_deref(), last.there().as_deref());
                    assert_eq!(next.settled(), one.settled(), "{name} {round}: {b:?} {h:?} {t:?}");
                    same = next.there() == last.there();
                    changed += usize::from(!same);
                    last = next;
                }
                assert!(same, "{name} {round}: {b:?} {h:?} {t:?}");
                // 收下 (選這台的) 之後，那一台也變成這台的
                let here = one.accepted(false);
                let three = merge(name, one.there().as_deref(), here.as_deref(), one.there().as_deref());
                assert!(three.settled(), "{name} {round}");
                if name != LESSONS {
                    assert_eq!(three.there(), here, "{name} {round}");
                }
            }
        }
        assert!(changed < 20, "{changed}");
    }

    #[test]
    fn huge_texts_do_not_take_all_the_memory() {
        let many = |p: &str| (0..60_000).map(|i| format!("{p}{i}\n")).collect::<String>();
        let r = m(&many("a"), &many("b"), &many("c"));
        assert!(r.clashes());
        assert_eq!(r.accepted(false).unwrap(), many("b"));
    }

    #[test]
    fn only_shared_files_are_synced() {
        for (n, want) in [
            ("CLAUDE.md", true),
            ("memory/a.md", true),
            ("lessons", true),
            ("CLAUDE.local.md", false),
            ("memory/../CLAUDE.md", false),
            ("lessons.md", false),
            (".claude/settings.json", false),
        ] {
            assert_eq!(synced(n), want, "{n}");
        }
    }
}
