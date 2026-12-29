//! Which names the card's own name server answers. Windows calls such a pattern
//! a namespace: ".corp.example" is the domain and everything under it,
//! "git.corp.example" is that host only.

/// Domains and exceptions together. All of them fit in one message.
pub const MAX_NAMES: usize = 200;

/// Strict, because the helper hands the result to Windows with full rights.
pub fn parse(s: &str) -> Result<String, String> {
    let bad = || format!("{:?} is not a name", s.chars().take(60).collect::<String>());
    let name = s.strip_prefix('.').unwrap_or(s);
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    };
    let last = name.rsplit('.').next().unwrap_or_default();
    // A last label of digits is an address; localhost must stay this machine.
    if name.len() > 253 || last == "localhost" || last.bytes().all(|b| b.is_ascii_digit()) || !name.split('.').all(label) {
        return Err(bad());
    }
    Ok(s.to_string())
}

pub fn parse_all(names: &[String], except: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    if names.len() + except.len() > MAX_NAMES {
        return Err(format!("more than {MAX_NAMES} names"));
    }
    let all = |list: &[String]| {
        let mut out = list.iter().map(|n| parse(n)).collect::<Result<Vec<_>, _>>()?;
        out.sort();
        out.dedup();
        Ok::<_, String>(out)
    };
    Ok((all(names)?, all(except)?))
}

/// `host` is one of the names that `pattern` stands for.
pub fn holds(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix('.') {
        Some(domain) => host.strip_suffix(domain).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')),
        None => pattern == host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names() {
        for ok in [".corp.example", "git.corp.example", ".corp", "_ldap.corp", "a-b.x1"] {
            assert_eq!(parse(ok).unwrap(), ok);
        }
        for bad in ["", ".", "..", "..corp", "corp.", "Corp", "*.corp", "a b", "a\0", "-a.b", "10.0.0.1", ".1", "localhost", ".localhost", "é.fr", "a/b"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse(&"a.".repeat(127)).is_err());
        let many = vec![".corp".to_string(); MAX_NAMES];
        assert_eq!(parse_all(&many, &[]).unwrap().0.len(), 1);
        assert!(parse_all(&many, &many[..1]).is_err());
    }

    #[test]
    fn a_leading_dot_means_the_whole_domain() {
        assert!(holds(".corp.example", "corp.example") && holds(".corp.example", "a.b.corp.example"));
        assert!(!holds(".corp.example", "notcorp.example"));
        assert!(holds("git.corp", "git.corp") && !holds("git.corp", "a.git.corp"));
    }
}
