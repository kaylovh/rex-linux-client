//! The session switcher: the sessions grouped by machine, filtered by what is typed, with a
//! row to create a session named by it when nothing matches.

/// A machine as the switcher lists it.
pub struct SwitchMachine<'a> {
    pub key: &'a str,
    pub name: &'a str,
    pub local: bool,
    pub connected: bool,
    /// (id, name), in sidebar order.
    pub sessions: Vec<(&'a str, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Header { name: String, local: bool },
    /// `n`: its place (1…9) for the Alt-N shortcut.
    Session { machine: String, id: String, name: String, current: bool, n: Option<u8> },
    /// Nothing matches what was typed: a new session with it as its name.
    Create { machine: String, label: String },
    NewSession,
    AddHost,
}

/// The rows for `query`: the matching sessions under their machines, then the fixed rows.
pub fn rows(ms: &[SwitchMachine], current: Option<(&str, &str)>, query: &str, shown_machine: Option<&str>) -> Vec<Row> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();
    let mut place = 0usize;
    let mut matched = false;
    for m in ms {
        let machine_hit = !q.is_empty() && m.name.to_lowercase().contains(&q);
        let mut header = Some(Row::Header { name: m.name.to_string(), local: m.local });
        for (id, name) in &m.sessions {
            place += 1;
            if !(q.is_empty() || machine_hit || name.to_lowercase().contains(&q)) {
                continue;
            }
            if let Some(h) = header.take() {
                out.push(h);
            }
            matched = true;
            out.push(Row::Session {
                machine: m.key.to_string(),
                id: id.to_string(),
                name: name.clone(),
                current: current == Some((m.key, *id)),
                n: (place <= 9).then_some(place as u8),
            });
        }
    }
    if !q.is_empty() && !matched {
        let target = ms.iter().find(|m| m.connected && Some(m.key) == shown_machine).or_else(|| ms.iter().find(|m| m.connected));
        if let Some(m) = target {
            out.push(Row::Create { machine: m.key.to_string(), label: query.trim().to_string() });
        }
    }
    out.push(Row::NewSession);
    out.push(Row::AddHost);
    out
}

/// The rows the keyboard can land on (not the machine headings).
pub fn selectable(rows: &[Row]) -> Vec<usize> {
    rows.iter().enumerate().filter(|(_, r)| !matches!(r, Row::Header { .. })).map(|(i, _)| i).collect()
}

/// `chosen` as it is now, or None when its session went away while the list was open.
pub fn resolve<'a>(rows_now: &'a [Row], chosen: &Row) -> Option<&'a Row> {
    match chosen {
        Row::Session { machine, id, .. } => rows_now.iter().find(|r| matches!(r, Row::Session { machine: m, id: i, .. } if m == machine && i == id)),
        other => rows_now.iter().find(|r| *r == other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms() -> Vec<SwitchMachine<'static>> {
        vec![
            SwitchMachine { key: "local", name: "This computer", local: true, connected: true, sessions: vec![("s1", "work".into()), ("s2", "api".into())] },
            SwitchMachine { key: "m:dev", name: "dev box", local: false, connected: true, sessions: vec![("s3", "build".into())] },
        ]
    }

    fn session(r: &Row) -> Option<(&str, &str, bool, Option<u8>)> {
        match r {
            Row::Session { machine, id, current, n, .. } => Some((machine.as_str(), id.as_str(), *current, *n)),
            _ => None,
        }
    }

    #[test]
    fn groups_and_numbers() {
        let r = rows(&ms(), Some(("local", "s2")), "", Some("local"));
        assert_eq!(r.len(), 7);
        assert!(matches!(&r[0], Row::Header { name, local: true } if name == "This computer"));
        assert_eq!(session(&r[1]), Some(("local", "s1", false, Some(1))));
        assert_eq!(session(&r[2]), Some(("local", "s2", true, Some(2))));
        assert!(matches!(&r[3], Row::Header { local: false, .. }));
        assert_eq!(session(&r[4]), Some(("m:dev", "s3", false, Some(3))));
        assert_eq!(r[5], Row::NewSession);
        assert_eq!(r[6], Row::AddHost);
    }

    #[test]
    fn filter_hides_empty_groups() {
        let r = rows(&ms(), None, "BUI", Some("local"));
        assert_eq!(r.iter().filter(|r| matches!(r, Row::Header { .. })).count(), 1);
        assert_eq!(session(&r[1]), Some(("m:dev", "s3", false, Some(3))));
        // A machine's name matches all its sessions.
        let r = rows(&ms(), None, "dev box", Some("local"));
        assert_eq!(r.iter().filter_map(session).count(), 1);
    }

    #[test]
    fn no_match_offers_create() {
        let r = rows(&ms(), None, " deploy ", Some("m:dev"));
        assert_eq!(r[0], Row::Create { machine: "m:dev".into(), label: "deploy".into() });
        assert_eq!(&r[1..], &[Row::NewSession, Row::AddHost]);
    }

    #[test]
    fn no_create_without_connection() {
        let mut m = ms();
        for x in &mut m {
            x.connected = false;
        }
        let r = rows(&m, None, "deploy", Some("local"));
        assert!(!r.iter().any(|r| matches!(r, Row::Create { .. })));
        // A shown machine that is down: the first connected one gets it.
        let mut m = ms();
        m[0].connected = false;
        let r = rows(&m, None, "deploy", Some("local"));
        assert_eq!(r[0], Row::Create { machine: "m:dev".into(), label: "deploy".into() });
    }

    #[test]
    fn headers_not_selectable() {
        let r = rows(&ms(), None, "", None);
        let s = selectable(&r);
        assert_eq!(s, vec![1, 2, 4, 5, 6]);
    }

    #[test]
    fn stale_row_is_ignored() {
        let before = rows(&ms(), None, "", None);
        let chosen = before[4].clone();
        let mut m = ms();
        m[1].sessions.clear();
        let now = rows(&m, None, "", None);
        assert_eq!(resolve(&now, &chosen), None);
        assert_eq!(resolve(&before, &chosen), Some(&chosen));
        assert_eq!(resolve(&now, &Row::NewSession), Some(&Row::NewSession));
    }
}
