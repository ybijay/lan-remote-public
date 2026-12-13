//! The Connect form's list of computers connected to before: each one's
//! address, the name the person gave it (optional), and its remembered PIN;
//! and what the Name and PIN boxes should show for the address being typed
//! or picked.

#![cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]

/// How many computers the Connect form's dropdown remembers.
pub const MAX_RECENT: usize = 8;

/// A computer connected to before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub address: String,
    /// The name the person typed for it; may be empty.
    pub name: String,
    /// Its remembered PIN (kept encrypted on disk, never in the list file).
    pub pin: String,
}

impl Entry {
    /// How the dropdown shows it: "study (192.168.1.31)", or the address.
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            self.address.clone()
        } else {
            format!("{} ({})", self.name, self.address)
        }
    }
}

/// A name as it can be saved: one line, no tabs, trimmed, at most 40
/// characters.
pub fn clean_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(40)
        .collect()
}

/// The saved list: one computer per line, `address<TAB>name` (or just the
/// address), most recent first, without repeats, at most `MAX_RECENT`.
pub fn parse_recent(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for line in text.lines() {
        let (address, name) = line.split_once('\t').unwrap_or((line, ""));
        let address = address.trim();
        if address.is_empty()
            || out.len() >= MAX_RECENT
            || out.iter().any(|e| e.address.eq_ignore_ascii_case(address))
        {
            continue;
        }
        out.push(Entry {
            address: address.to_string(),
            name: clean_name(name),
            pin: String::new(),
        });
    }
    out
}

/// The list file's text for `list`.
pub fn format_recent(list: &[Entry]) -> String {
    list.iter()
        .map(|e| {
            if e.name.is_empty() {
                format!("{}\n", e.address)
            } else {
                format!("{}\t{}\n", e.address, e.name)
            }
        })
        .collect()
}

/// `list` with `entry` moved to the front (an empty name keeps the name it
/// had); also returns the entries that fell off the end.
pub fn with_recent(mut list: Vec<Entry>, mut entry: Entry) -> (Vec<Entry>, Vec<Entry>) {
    if let Some(i) = list
        .iter()
        .position(|e| e.address.eq_ignore_ascii_case(&entry.address))
    {
        let old = list.remove(i);
        if entry.name.is_empty() {
            entry.name = old.name;
        }
    }
    list.insert(0, entry);
    let dropped = list.split_off(list.len().min(MAX_RECENT));
    (list, dropped)
}

/// The computer the address box means: typed as its address, picked from
/// the list (its label), or typed as its name.
pub fn find<'a>(recent: &'a [Entry], text: &str) -> Option<&'a Entry> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    recent
        .iter()
        .find(|e| e.address.eq_ignore_ascii_case(t) || e.label() == t)
        .or_else(|| {
            recent
                .iter()
                .find(|e| !e.name.is_empty() && e.name.eq_ignore_ascii_case(t))
        })
}

/// The address to connect to for what the address box shows.
pub fn address_of(recent: &[Entry], text: &str) -> String {
    find(recent, text).map_or_else(|| text.trim().to_string(), |e| e.address.clone())
}

/// What the Name and PIN boxes should change to when the address box shows
/// `text`: a known computer's name and PIN; or both empty when they still
/// hold what was filled in earlier (`auto`) for another computer. None
/// leaves them as they are (e.g. typed by the person).
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn fill_for(
    recent: &[Entry],
    text: &str,
    current: (&str, &str),
    auto: &mut Option<(String, String)>,
) -> Option<(String, String)> {
    let found = find(recent, text).filter(|e| !e.name.is_empty() || !e.pin.is_empty());
    match found {
        Some(e) => {
            let new = (e.name.clone(), e.pin.clone());
            *auto = Some(new.clone());
            ((new.0.as_str(), new.1.as_str()) != current).then_some(new)
        }
        None if current != ("", "")
            && auto.as_ref().map(|(n, p)| (n.as_str(), p.as_str())) == Some(current) =>
        {
            *auto = None;
            Some((String::new(), String::new()))
        }
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(address: &str, name: &str, pin: &str) -> Entry {
        Entry {
            address: address.into(),
            name: name.into(),
            pin: pin.into(),
        }
    }

    fn recent() -> Vec<Entry> {
        vec![
            e("192.168.1.10", "study", "1234"),
            e("192.168.1.20", "", "abcdef"),
            e("192.168.1.30", "", ""),
        ]
    }

    fn pair(n: &str, p: &str) -> Option<(String, String)> {
        Some((n.into(), p.into()))
    }

    #[test]
    fn picking_a_computer_fills_in_its_name_and_pin() {
        let r = recent();
        let mut auto = None;
        // Picked from the list: the box shows its label.
        assert_eq!(
            fill_for(&r, "study (192.168.1.10)", ("", ""), &mut auto),
            pair("study", "1234")
        );
        // Then another one: its name (none) and PIN replace the first's.
        assert_eq!(
            fill_for(&r, "192.168.1.20", ("study", "1234"), &mut auto),
            pair("", "abcdef")
        );
        // Typing a known name works too.
        assert_eq!(
            fill_for(&r, "Study", ("", "abcdef"), &mut auto),
            pair("study", "1234")
        );
    }

    #[test]
    fn a_new_address_clears_filled_in_values_but_not_typed_ones() {
        let r = recent();
        let mut auto = None;
        fill_for(&r, "192.168.1.10", ("", ""), &mut auto);
        assert_eq!(
            fill_for(&r, "192.168.1.1", ("study", "1234"), &mut auto),
            pair("", "")
        );
        let mut auto = None;
        assert_eq!(
            fill_for(&r, "192.168.1.1", ("office", "typed"), &mut auto),
            None
        );
        // Nothing remembered for .30: what was typed stays.
        assert_eq!(
            fill_for(&r, "192.168.1.30", ("office", "typed"), &mut auto),
            None
        );
    }

    #[test]
    fn the_address_comes_from_the_label_or_the_name() {
        let r = recent();
        assert_eq!(address_of(&r, "study (192.168.1.10)"), "192.168.1.10");
        assert_eq!(address_of(&r, " study "), "192.168.1.10");
        assert_eq!(address_of(&r, "192.168.1.99"), "192.168.1.99");
        assert_eq!(e("1.2.3.4", "", "").label(), "1.2.3.4");
    }

    #[test]
    fn list_file_round_trips_and_reads_the_old_format() {
        let list = parse_recent("1.1.1.1\tstudy\n2.2.2.2\n\n1.1.1.1\tdup\n");
        assert_eq!(list, [e("1.1.1.1", "study", ""), e("2.2.2.2", "", "")]);
        assert_eq!(parse_recent(&format_recent(&list)), list);
        // Before names: one address per line.
        assert_eq!(parse_recent("3.3.3.3\n"), [e("3.3.3.3", "", "")]);
    }

    #[test]
    fn recent_list_is_most_recent_first_and_keeps_names() {
        let list = vec![e("a", "A box", ""), e("b", "", ""), e("c", "", "")];
        let (list, dropped) = with_recent(list, e("c", "", ""));
        assert_eq!(
            list.iter().map(|e| e.address.as_str()).collect::<Vec<_>>(),
            ["c", "a", "b"]
        );
        assert!(dropped.is_empty());
        // Connecting again without a name keeps the old one.
        let (list, _) = with_recent(list, e("A", "", ""));
        assert_eq!(list[0], e("A", "A box", ""));
        let full: Vec<Entry> = (0..MAX_RECENT).map(|i| e(&i.to_string(), "", "")).collect();
        let (list, dropped) = with_recent(full, e("new", "", ""));
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0].address, "new");
        assert_eq!(dropped, [e(&(MAX_RECENT - 1).to_string(), "", "")]);
    }

    #[test]
    fn names_are_one_short_line() {
        assert_eq!(clean_name("  mac\tboy\n "), "mac boy");
        assert_eq!(clean_name(&"x".repeat(60)).len(), 40);
    }
}
