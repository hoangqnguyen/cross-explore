//! Sorting rows: folders first, natural (numeric-aware, case-insensitive)
//! name order, like the web UI's Intl.Collator comparator.

use crate::format::{ext_of, type_label};
use cx_core::Entry;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortKey {
    Name,
    Modified,
    Type,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortSpec {
    pub key: SortKey,
    pub desc: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        SortSpec { key: SortKey::Name, desc: false }
    }
}

/// Natural order: digits compare by value, letters without case or accents.
/// Allocation-free (it runs O(n log n) times per sort of a big folder).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);
    loop {
        let (x, y) = match (ab.get(i), bb.get(j)) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&x), Some(&y)) => (x, y),
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let si = i;
            while ab.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            let sj = j;
            while bb.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            let ta = trim_zeros(&ab[si..i]);
            let tb = trim_zeros(&bb[sj..j]);
            let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
            if o != Ordering::Equal {
                return o;
            }
        } else if x.is_ascii() && y.is_ascii() {
            let o = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
            if o != Ordering::Equal {
                return o;
            }
            i += 1;
            j += 1;
        } else {
            // Both indices sit on char boundaries: only whole chars are skipped.
            let cx = a[i..].chars().next().unwrap_or_default();
            let cy = b[j..].chars().next().unwrap_or_default();
            let o = fold(cx).cmp(&fold(cy));
            if o != Ordering::Equal {
                return o;
            }
            i += cx.len_utf8();
            j += cy.len_utf8();
        }
    }
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|c| **c == b'0').count();
    &d[n..]
}

fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        _ => c,
    }
}

/// Folders always come first, like Explorer; ties break by name.
pub fn compare(spec: SortSpec, a: &Entry, b: &Entry) -> Ordering {
    if a.is_dir != b.is_dir {
        return if a.is_dir { Ordering::Less } else { Ordering::Greater };
    }
    let key = match spec.key {
        SortKey::Name => natural_cmp(&a.name, &b.name),
        SortKey::Size => a.size.cmp(&b.size),
        SortKey::Modified => a.modified.unwrap_or(0).cmp(&b.modified.unwrap_or(0)),
        SortKey::Type => type_cmp(a, b),
    };
    let key = if spec.desc { key.reverse() } else { key };
    key.then_with(|| natural_cmp(&a.name, &b.name))
}

/// By extension, then by type label ("PNG Image"). A file's label follows
/// from its lowercased extension alone, so the usual case (two ASCII
/// extensions) is decided without building any string.
fn type_cmp(a: &Entry, b: &Entry) -> Ordering {
    if !a.is_dir && !b.is_dir {
        let (ra, rb) = (raw_ext(&a.name), raw_ext(&b.name));
        if ra.is_ascii() && rb.is_ascii() {
            if ra.eq_ignore_ascii_case(rb) {
                return Ordering::Equal;
            }
            // On ASCII, natural_cmp already ignores case.
            let o = natural_cmp(ra, rb);
            if o != Ordering::Equal {
                return o;
            }
        }
    } else if a.is_dir && b.is_dir {
        return natural_cmp(dir_label(a), dir_label(b));
    }
    type_cmp_slow(a, b)
}

/// `type_label` of a folder, without allocating.
fn dir_label(e: &Entry) -> &'static str {
    // No non-ASCII character lowercases to ASCII "app".
    if raw_ext(&e.name).eq_ignore_ascii_case("app") {
        "Application"
    } else if e.kind == cx_core::EntryKind::Symlink {
        "Folder alias"
    } else {
        "File folder"
    }
}

fn type_cmp_slow(a: &Entry, b: &Entry) -> Ordering {
    let ea = if a.is_dir { String::new() } else { ext_of(&a.name) };
    let eb = if b.is_dir { String::new() } else { ext_of(&b.name) };
    natural_cmp(&ea, &eb).then_with(|| natural_cmp(&type_label(a), &type_label(b)))
}

/// The extension as written (what `ext_of` lowercases).
fn raw_ext(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_order_matches_labels() {
        let names = [
            "a.png", "b.PNG", "c.jpg", "d.Jpg", "e", ".hidden", "f.tar.gz", "g.mp3", "h.mp03", "i.txt", "j.TXT", "k.é", "l.É", "m.e", "n.7z",
            "o.Md", "p.pdf", "q.", "r.rs", "s.RS", "t.html", "Mail.app", "x.APP", "y.ap",
        ];
        // Some of them symlinks (a folder alias's label differs).
        let entry = |n: &str, dir: bool| Entry {
            name: n.into(),
            is_dir: dir,
            kind: match (n.len() % 3, dir) {
                (0, _) => cx_core::EntryKind::Symlink,
                (_, true) => cx_core::EntryKind::Dir,
                _ => cx_core::EntryKind::File,
            },
            size: 0,
            modified: None,
            created: None,
            hidden: false,
            readonly: false,
            executable: false,
        };
        for dir in [false, true] {
            for a in names {
                for b in names {
                    let (x, y) = (entry(a, dir), entry(b, dir));
                    assert_eq!(type_cmp(&x, &y), type_cmp_slow(&x, &y), "{a} vs {b}");
                }
            }
        }
    }
    /// The straightforward version natural_cmp must agree with.
    fn reference(a: &str, b: &str) -> Ordering {
        let mut ai = a.chars().peekable();
        let mut bi = b.chars().peekable();
        loop {
            match (ai.peek().copied(), bi.peek().copied()) {
                (None, None) => return Ordering::Equal,
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                    let mut na = String::new();
                    while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                        na.push(c);
                        ai.next();
                    }
                    let mut nb = String::new();
                    while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                        nb.push(c);
                        bi.next();
                    }
                    let ta = na.trim_start_matches('0');
                    let tb = nb.trim_start_matches('0');
                    let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                (Some(x), Some(y)) => {
                    let o = fold(x).cmp(&fold(y));
                    if o != Ordering::Equal {
                        return o;
                    }
                    ai.next();
                    bi.next();
                }
            }
        }
    }

    #[test]
    fn natural_matches_reference() {
        let alphabet: Vec<char> = "aAbZz09 1._-éÉàñçÖ€日".chars().collect();
        let mut seed = 0x2545F4914F6CDD1Du64;
        let mut rnd = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let words: Vec<String> = (0..400).map(|_| (0..rnd(9)).map(|_| alphabet[rnd(alphabet.len())]).collect()).collect();
        for a in &words {
            for b in words.iter().take(120) {
                assert_eq!(natural_cmp(a, b), reference(a, b), "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn natural() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("Apple", "apple"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
    }
}
