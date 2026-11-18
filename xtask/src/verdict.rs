//! Pure logic: decide whether a QEMU serial log satisfies the expected
//! (in-order) and forbidden (must-not-appear) strings.

pub struct Verdict {
    pub ok: bool,
    pub missing: Vec<String>,
    pub forbidden: Vec<String>,
}

/// `expects` must appear in `log` IN ORDER (as an ordered subsequence).
/// `nots` must not appear anywhere in `log`.
pub fn check(log: &str, expects: &[String], nots: &[String]) -> Verdict {
    let mut missing: Vec<String> = Vec::new();
    let mut pos = 0usize;
    for e in expects {
        match log[pos..].find(e.as_str()) {
            Some(off) => pos += off + e.len(),
            None => missing.push(e.clone()),
        }
    }

    let forbidden: Vec<String> = nots
        .iter()
        .filter(|n| log.contains(n.as_str()))
        .cloned()
        .collect();

    let ok = missing.is_empty() && forbidden.is_empty();
    Verdict {
        ok,
        missing,
        forbidden,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn in_order_ok() {
        let v = check("A B C", &s(&["A", "B", "C"]), &[]);
        assert!(v.ok);
        assert!(v.missing.is_empty());
        assert!(v.forbidden.is_empty());
    }

    #[test]
    fn out_of_order_not_ok() {
        let v = check("A B", &s(&["B", "A"]), &[]);
        assert!(!v.ok);
        assert_eq!(v.missing, vec!["A".to_string()]);
    }

    #[test]
    fn one_missing_listed() {
        let v = check("A C", &s(&["A", "B", "C"]), &[]);
        assert!(!v.ok);
        assert_eq!(v.missing, vec!["B".to_string()]);
    }

    #[test]
    fn forbidden_present_not_ok() {
        let v = check("A B", &s(&["A"]), &s(&["B"]));
        assert!(!v.ok);
        assert_eq!(v.forbidden, vec!["B".to_string()]);
    }

    #[test]
    fn empty_ok() {
        let v = check("anything at all", &[], &[]);
        assert!(v.ok);
        assert!(v.missing.is_empty());
        assert!(v.forbidden.is_empty());
    }
}
