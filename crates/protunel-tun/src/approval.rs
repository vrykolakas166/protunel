//! What an administrator allowed one account to lead to the card. Turning it on is
//! free, and so are private ranges; a public range or a domain needs a yes once,
//! because the helper takes requests from any program of that account.

use std::path::{Path, PathBuf};

use crate::names;
use crate::net::{self, Net};

/// Items in one question: a person has to read them all.
pub const AT_ONCE: usize = 30;
/// Their length together, well within what Windows takes as arguments.
pub const TEXT_AT_ONCE: usize = 1500;
const MAX_ITEMS: usize = 1000;

/// Never public, so nothing outside can be taken over with them.
fn free_range(net: &Net) -> bool {
    [("10.0.0.0", 8), ("172.16.0.0", 12), ("192.168.0.0", 16), ("100.64.0.0", 10)]
        .iter()
        .any(|(ip, prefix)| Net::new(ip.parse().expect("an address"), *prefix).covers(net))
}

fn free_name(name: &str) -> bool {
    [".internal", ".home.arpa"].iter().any(|free| covers(free, name))
}

/// Every host that `name` stands for is also one of `wide`.
fn covers(wide: &str, name: &str) -> bool {
    match name.strip_prefix('.') {
        Some(domain) => wide.starts_with('.') && names::holds(wide, domain),
        None => names::holds(wide, name),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Approved {
    ranges: Vec<Net>,
    names: Vec<String>,
}

impl Approved {
    /// One item per line. A missing or damaged list allows nothing more.
    pub fn load(path: &Path) -> Self {
        let mut found = Self::default();
        for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
            let _ = found.add(line);
        }
        found
    }

    /// Whole or not at all. The folder must be one only administrators can write.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let lines: String = self.ranges.iter().map(Net::to_string).chain(self.names.iter().cloned()).map(|l| l + "\n").collect();
        let new = path.with_extension("new");
        let folder = path.parent().ok_or("no folder for the list")?;
        std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&new, lines))
            .and_then(|()| std::fs::rename(&new, path))
            .map_err(|e| format!("writing {}: {e}", path.display()))
    }

    fn add(&mut self, item: &str) -> Result<(), String> {
        if item.contains('/') {
            let range = net::parse(item)?;
            if !self.ranges.iter().any(|r| r.covers(&range)) {
                self.ranges.retain(|r| !range.covers(r));
                self.ranges.push(range);
            }
        } else {
            let name = names::parse(item)?;
            if !self.names.iter().any(|n| covers(n, &name)) {
                self.names.retain(|n| !covers(&name, n));
                self.names.push(name);
            }
        }
        if self.ranges.len() + self.names.len() > MAX_ITEMS {
            return Err(format!("more than {MAX_ITEMS} approved networks"));
        }
        Ok(())
    }

    /// The allowed ones, and those still to be approved.
    pub fn ranges(&self, asked: &[Net]) -> (Vec<Net>, Vec<Net>) {
        asked.iter().copied().partition(|n| free_range(n) || self.ranges.iter().any(|r| r.covers(n)))
    }

    /// The same for patterns as in [`crate::names`].
    pub fn names(&self, asked: Vec<String>) -> (Vec<String>, Vec<String>) {
        asked.into_iter().partition(|n| free_name(n) || self.names.iter().any(|a| covers(a, n)))
    }
}

/// Checks what the person is about to be asked. All of it: one item that makes no
/// sense may be there only to confuse them.
pub fn check(items: &[String]) -> Result<(), String> {
    if items.is_empty() || items.len() > AT_ONCE || items.iter().map(|i| i.len() + 1).sum::<usize>() > TEXT_AT_ONCE {
        return Err("no networks to approve, or too many at once".into());
    }
    items.iter().try_for_each(|item| Approved::default().add(item))
}

/// Adds `items`, which passed [`check`] and an administrator said yes to.
pub fn approve(path: &Path, items: &[String]) -> Result<(), String> {
    check(items)?;
    let mut approved = Approved::load(path);
    items.iter().try_for_each(|item| approved.add(item))?;
    approved.save(path)
}

/// As many of `items` as one question takes.
pub fn first_batch(items: &[String]) -> Vec<String> {
    let mut length = 0;
    items.iter().take(AT_ONCE).take_while(|i| { length += i.len() + 1; length <= TEXT_AT_ONCE }).cloned().collect()
}

/// The list of a Linux user, or of a Windows account by its SID.
pub fn list_of(account: &str) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let sid = account.strip_prefix("S-1-").filter(|rest| account.len() <= 184 && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
        sid.ok_or("not an account")?;
        Ok(crate::win::service::home()?.join("approved").join(account))
    }
    #[cfg(not(windows))]
    {
        let uid: u32 = account.parse().map_err(|_| "not an account")?;
        Ok(Path::new("/var/lib/protunel/approved").join(uid.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nets(list: &[&str]) -> Vec<Net> {
        list.iter().map(|n| net::parse(n).unwrap()).collect()
    }
    fn texts(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn private_networks_are_free() {
        let none = Approved::default();
        let free = nets(&["10.0.0.0/8", "172.16.0.0/12", "172.31.9.0/24", "192.168.1.1/32", "100.64.0.0/10"]);
        assert_eq!(none.ranges(&free), (free.clone(), vec![]));
        let public = nets(&["8.8.8.0/24", "172.0.0.0/8", "172.32.0.0/16", "192.0.0.0/8", "100.128.0.0/16"]);
        assert_eq!(none.ranges(&public), (vec![], public.clone()));
        let free = texts(&[".internal", ".corp.internal", "git.home.arpa"]);
        assert_eq!(none.names(free.clone()), (free, vec![]));
        let asked = texts(&[".corp.example", "internal.example", ".notinternal", ".arpa"]);
        assert_eq!(none.names(asked.clone()), (vec![], asked));
    }

    #[test]
    fn an_approval_covers_what_is_inside_it() {
        let folder = std::env::temp_dir().join(format!("protunel-approved-{}", std::process::id()));
        let list = folder.join("some").join("1000");
        approve(&list, &texts(&["203.0.113.0/25", "git.corp.example"])).unwrap();
        approve(&list, &texts(&["203.0.112.0/23", ".corp.example", "one.example"])).unwrap();
        let approved = Approved::load(&list);
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "203.0.112.0/23\n.corp.example\none.example\n");
        let (yes, no) = approved.ranges(&nets(&["203.0.113.7/32", "203.0.0.0/16", "198.51.100.0/24"]));
        assert_eq!((yes, no), (nets(&["203.0.113.7/32"]), nets(&["203.0.0.0/16", "198.51.100.0/24"])));
        let (yes, no) = approved.names(texts(&[".corp.example", "a.b.corp.example", "one.example", ".one.example", ".example"]));
        assert_eq!((yes, no), (texts(&[".corp.example", "a.b.corp.example", "one.example"]), texts(&[".one.example", ".example"])));

        // One bad item, and nothing is approved.
        assert!(approve(&list, &texts(&[".new.example", "0.0.0.0/0"])).is_err());
        assert_eq!(Approved::load(&list), approved);
        std::fs::write(&list, "0.0.0.0/0\nnot a name\n.kept.example\n").unwrap();
        assert_eq!(Approved::load(&list), Approved { ranges: vec![], names: texts(&[".kept.example"]) });
        std::fs::remove_dir_all(folder).unwrap();
        assert_eq!(Approved::load(&list), Approved::default());
    }

    #[test]
    fn a_question_can_be_read() {
        assert!(check(&[]).is_err());
        for bad in ["", "a b", "--help", "10.0.0.0/8 ", "a.example\nb.example", "../x"] {
            assert!(check(&texts(&["good.example", bad])).is_err(), "{bad:?}");
        }
        let many: Vec<String> = (0..100).map(|i| format!(".d{i}.example")).collect();
        assert!(check(&many).is_err());
        assert_eq!(first_batch(&many).len(), AT_ONCE);
        let long = vec![format!(".{}example", "a.".repeat(100)); 20];
        check(&first_batch(&long)).unwrap();
    }

    #[test]
    fn accounts_cannot_name_other_files() {
        for bad in ["", "../1000", "root", "1000/x", "S-1-5/..", "S-1-5.x"] {
            assert!(list_of(bad).is_err(), "{bad:?}");
        }
    }
}
