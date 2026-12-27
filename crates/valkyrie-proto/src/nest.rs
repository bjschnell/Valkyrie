//! Home's sessions, each under the one whose agent started it (backlog #668).
//! Only how they're drawn: the tab order, and what Alt+digit goes to, stay as
//! they are. The web app's is `nest` in web/src/lib/sessionOrder.ts.

use crate::SessionInfo;
use std::collections::HashMap;

/// How many levels a row steps in at most: an orchestrator's, then a feature
/// orchestrator's. Deeper ones are drawn at the last.
pub const MAX_INDENT: usize = 2;

/// A tab's place on Home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nested {
    /// Its index in the tabs given.
    pub tab: usize,
    /// How many tabs it's under.
    pub depth: usize,
    /// The tab it's under, whose others under it it can be moved among.
    pub under: Option<usize>,
}

/// `tabs`, the listed ones in tab order, as Home draws them: each followed by those
/// its sessions started, which keep their order. A tab is as its first pane was
/// started; one whose starter isn't in the list stands on its own.
pub fn nest(tabs: &[Vec<&SessionInfo>]) -> Vec<Nested> {
    let tab_of: HashMap<_, _> = tabs
        .iter()
        .enumerate()
        .flat_map(|(i, tab)| tab.iter().map(move |s| (s.id, i)))
        .collect();
    let under: Vec<Option<usize>> = tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let by = tab.first()?.started_by?;
            tab_of.get(&by).copied().filter(|&up| up != i)
        })
        .collect();
    let mut out = Vec::with_capacity(tabs.len());
    let mut placed = vec![false; tabs.len()];
    // The tops, then what panes moved between tabs left under each other.
    let tops = (0..tabs.len()).filter(|&i| under[i].is_none());
    for top in tops.chain(0..tabs.len()) {
        let mut next = vec![(top, 0, None)];
        while let Some((tab, depth, up)) = next.pop() {
            if std::mem::replace(&mut placed[tab], true) {
                continue;
            }
            out.push(Nested {
                tab,
                depth,
                under: up,
            });
            let started = (0..tabs.len()).rev().filter(|&i| under[i] == Some(tab));
            next.extend(started.map(|i| (i, depth + 1, Some(tab))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionId;

    fn session(id: SessionId, started_by: Option<SessionId>) -> SessionInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": "", "command": [], "cwd": "/", "pid": null,
            "created_unix": 0, "title": null, "clients": 0, "exited": null,
            "started_by": started_by,
        }))
        .unwrap()
    }

    /// Each tab's first session and depth, as drawn, from tabs of (id, starter).
    fn drawn(tabs: &[&[(SessionId, Option<SessionId>)]]) -> Vec<(SessionId, usize)> {
        let tabs: Vec<Vec<SessionInfo>> = tabs
            .iter()
            .map(|t| t.iter().map(|&(id, by)| session(id, by)).collect())
            .collect();
        let refs: Vec<Vec<&SessionInfo>> = tabs.iter().map(|t| t.iter().collect()).collect();
        nest(&refs)
            .iter()
            .map(|n| (tabs[n.tab][0].id, n.depth))
            .collect()
    }

    #[test]
    fn a_session_goes_under_its_starter_in_tab_order() {
        assert_eq!(
            drawn(&[
                &[(1, None)],
                &[(2, None)],
                &[(4, Some(1))],
                &[(3, Some(1))],
                &[(5, Some(4))]
            ]),
            [(1, 0), (4, 1), (5, 2), (3, 1), (2, 0)]
        );
    }

    #[test]
    fn one_whose_starter_is_gone_stands_on_its_own() {
        assert_eq!(drawn(&[&[(1, None)], &[(3, Some(2))]]), [(1, 0), (3, 0)]);
    }

    #[test]
    fn a_split_tab_is_one_and_goes_by_its_first_pane() {
        assert_eq!(
            drawn(&[
                // The agent opened 2 beside itself.
                &[(1, None), (2, Some(1))],
                // And 3 from that pane; 4 was split into 3's tab.
                &[(5, None)],
                &[(3, Some(2)), (4, None)],
            ]),
            [(1, 0), (3, 1), (5, 0)]
        );
    }

    #[test]
    fn tabs_under_each_other_are_all_still_drawn() {
        assert_eq!(
            drawn(&[&[(5, Some(3)), (4, Some(1))], &[(3, Some(4))], &[(6, None)]]),
            [(6, 0), (5, 0), (3, 1)]
        );
    }
}
