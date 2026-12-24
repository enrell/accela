//! The tab list behind the sidebar: order, groups and which tab is active. Generic over
//! the pane so every rule is tested without a window.

use crate::panes::Node;

pub type TabId = u64;
pub type GroupId = u64;

#[derive(Clone, Debug, PartialEq)]
pub struct Tab<T> {
    pub id: TabId,
    pub root: Node<T>,
    /// The pane that had focus last (restored when switching back to this tab).
    pub focused: T,
    /// Only the focused pane is shown, filling the tab.
    pub zoomed: bool,
    /// Input typed in one pane goes to all of them.
    pub broadcast: bool,
    /// Given by the user; otherwise the title follows what's running.
    pub name: Option<String>,
    pub color: Option<u8>,
    pub group: Option<GroupId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
    pub color: Option<u8>,
    pub collapsed: bool,
}

/// Where to put a tab that is being moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Next to another tab, joining its group.
    Before(TabId),
    After(TabId),
    /// At the end of a group (`None`: the tabs without a group).
    EndOf(Option<GroupId>),
}

/// Tabs in the order the sidebar shows them: first the ones without a group, then each
/// group's. Groups without tabs don't exist.
#[derive(Clone, Debug)]
pub struct Tabs<T> {
    list: Vec<Tab<T>>,
    groups: Vec<Group>,
    /// Tab ids, most recently used last. The last one is the active tab.
    used: Vec<TabId>,
    next_id: u64,
}

impl<T: Copy + PartialEq> Default for Tabs<T> {
    fn default() -> Self {
        Self { list: Vec::new(), groups: Vec::new(), used: Vec::new(), next_id: 1 }
    }
}

impl<T: Copy + PartialEq> Tabs<T> {
    pub fn list(&self) -> &[Tab<T>] {
        &self.list
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn index(&self, id: TabId) -> Option<usize> {
        self.list.iter().position(|t| t.id == id)
    }

    pub fn get(&self, id: TabId) -> Option<&Tab<T>> {
        self.list.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab<T>> {
        self.list.iter_mut().find(|t| t.id == id)
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn group_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.used.last().copied()
    }

    pub fn active(&self) -> Option<&Tab<T>> {
        self.get(self.active_id()?)
    }

    pub fn active_mut(&mut self) -> Option<&mut Tab<T>> {
        self.get_mut(self.active_id()?)
    }

    pub fn with_pane(&self, pane: T) -> Option<&Tab<T>> {
        self.list.iter().find(|t| t.root.contains(pane))
    }

    pub fn with_pane_mut(&mut self, pane: T) -> Option<&mut Tab<T>> {
        self.list.iter_mut().find(|t| t.root.contains(pane))
    }

    fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// Add a tab right below the active one (and in its group), or at the end of `group`
    /// when given. It doesn't become active.
    pub fn insert(&mut self, root: Node<T>, focused: T, group: Option<Option<GroupId>>) -> TabId {
        let id = self.fresh_id();
        let tab = Tab { id, root, focused, zoomed: false, broadcast: false, name: None, color: None, group: None };
        self.list.push(tab);
        self.used.insert(0, id);
        match (group, self.active_id()) {
            (Some(g), _) => self.place(id, Place::EndOf(g)),
            (None, Some(active)) if active != id => self.place(id, Place::After(active)),
            _ => {}
        }
        id
    }

    pub fn activate(&mut self, id: TabId) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.used.retain(|t| *t != id);
        self.used.push(id);
        true
    }

    /// Remove a tab. If it was active, its neighbor below (or above) takes over.
    pub fn remove(&mut self, id: TabId) -> Option<Tab<T>> {
        let i = self.index(id)?;
        let was_active = self.active_id() == Some(id);
        let tab = self.list.remove(i);
        self.used.retain(|t| *t != id);
        if was_active {
            // Prefer a neighbor from the same group.
            let near = [self.list.get(i), i.checked_sub(1).and_then(|p| self.list.get(p))];
            let same = near.iter().flatten().find(|t| t.group == tab.group);
            if let Some(next) = same.or(near.iter().flatten().next()).map(|t| t.id) {
                self.activate(next);
            }
        }
        self.prune(tab.group);
        Some(tab)
    }

    /// The tab `step` places after the active one, wrapping around.
    pub fn step(&self, step: isize) -> Option<TabId> {
        let i = self.index(self.active_id()?)? as isize;
        let n = self.list.len() as isize;
        Some(self.list[(i + step).rem_euclid(n) as usize].id)
    }

    /// The tab used before the active one.
    pub fn previous(&self) -> Option<TabId> {
        self.used.iter().rev().nth(1).copied()
    }

    pub fn place(&mut self, id: TabId, place: Place) {
        let target = match place {
            Place::Before(t) | Place::After(t) if t == id => return,
            Place::Before(t) | Place::After(t) => match self.get(t) {
                Some(t) => t.group,
                None => return,
            },
            Place::EndOf(g) if g.is_none_or(|g| self.group(g).is_some()) => g,
            Place::EndOf(_) => return,
        };
        let Some(from) = self.index(id) else { return };
        let mut tab = self.list.remove(from);
        let old = std::mem::replace(&mut tab.group, target);
        let at = match place {
            Place::Before(t) => self.index(t),
            Place::After(t) => self.index(t).map(|i| i + 1),
            Place::EndOf(_) => None,
        };
        self.list.insert(at.unwrap_or(self.list.len()), tab);
        self.normalize();
        self.prune(old);
    }

    /// Move a tab one place up or down, walking into and out of groups on the way.
    pub fn nudge(&mut self, id: TabId, down: bool) {
        let Some(i) = self.index(id) else { return };
        let group = self.list[i].group;
        let next = if down { self.list.get(i + 1) } else { i.checked_sub(1).map(|p| &self.list[p]) };
        match next {
            Some(n) if n.group == group => {
                self.place(id, if down { Place::After(n.id) } else { Place::Before(n.id) });
            }
            // Edge of the group: step into the next one instead of jumping over a tab.
            Some(n) if down => self.place(id, Place::Before(n.id)),
            Some(n) => self.place(id, Place::After(n.id)),
            // Above the first group is the area without groups, which may be empty.
            None if !down && group.is_some() => self.place(id, Place::EndOf(None)),
            None => {}
        }
    }

    /// Create a group holding `tab`, placed where its old group was.
    pub fn new_group(&mut self, tab: TabId, name: &str) -> Option<GroupId> {
        let old = self.get(tab)?.group;
        let id = self.fresh_id();
        let at = old.and_then(|o| self.groups.iter().position(|g| g.id == o)).map_or(self.groups.len(), |i| i + 1);
        self.groups.insert(at, Group { id, name: name.to_string(), color: None, collapsed: false });
        self.place(tab, Place::EndOf(Some(id)));
        Some(id)
    }

    /// Dissolve a group; its tabs stay.
    pub fn ungroup(&mut self, group: GroupId) {
        for t in self.list.iter_mut().filter(|t| t.group == Some(group)) {
            t.group = None;
        }
        self.normalize();
        self.prune(Some(group));
    }

    pub fn move_group(&mut self, group: GroupId, before: Option<GroupId>) {
        let Some(from) = self.groups.iter().position(|g| g.id == group) else { return };
        if before == Some(group) {
            return;
        }
        let g = self.groups.remove(from);
        let at = before.and_then(|b| self.groups.iter().position(|g| g.id == b)).unwrap_or(self.groups.len());
        self.groups.insert(at, g);
        self.normalize();
    }

    /// Restore groups saved earlier: call before inserting their tabs, and [`Self::prune_all`]
    /// after. Returns the ids they have here.
    pub fn restore_groups(&mut self, groups: Vec<Group>) -> Vec<GroupId> {
        groups
            .into_iter()
            .map(|g| {
                let id = self.fresh_id();
                self.groups.push(Group { id, ..g });
                id
            })
            .collect()
    }

    fn normalize(&mut self) {
        let order =
            |g: Option<GroupId>| g.and_then(|g| self.groups.iter().position(|x| x.id == g)).map_or(0, |i| i + 1);
        let mut list = std::mem::take(&mut self.list);
        list.sort_by_key(|t| order(t.group));
        self.list = list;
    }

    /// Forget a group that was left without tabs.
    fn prune(&mut self, group: Option<GroupId>) {
        if group.is_some() && !self.list.iter().any(|t| t.group == group) {
            self.groups.retain(|g| Some(g.id) != group);
        }
    }

    /// Forget restored groups that no restored tab was in.
    pub fn prune_all(&mut self) {
        for g in self.groups.iter().map(|g| g.id).collect::<Vec<_>>() {
            self.prune(Some(g));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(n: u32) -> (Tabs<u32>, Vec<TabId>) {
        let mut t = Tabs::default();
        let ids = (0..n)
            .map(|i| {
                let id = t.insert(Node::Leaf(i), i, None);
                t.activate(id);
                id
            })
            .collect();
        (t, ids)
    }

    /// `0 1 a[2 3]`: panes in order, groups by name.
    fn show(t: &Tabs<u32>) -> String {
        let mut out: Vec<String> = Vec::new();
        let panes = |g: Option<GroupId>| {
            let v: Vec<String> = t.list().iter().filter(|t| t.group == g).map(|t| t.focused.to_string()).collect();
            v.join(" ")
        };
        if t.list().iter().any(|t| t.group.is_none()) {
            out.push(panes(None));
        }
        out.extend(t.groups().iter().map(|g| format!("{}[{}]", g.name, panes(Some(g.id)))));
        // The list itself must already be in display order.
        let flat: Vec<String> = t.list().iter().map(|t| t.focused.to_string()).collect();
        let shown: String = out.join(" ").replace(|c: char| !c.is_ascii_digit(), " ");
        assert_eq!(shown.split_whitespace().collect::<Vec<_>>(), flat);
        out.join(" ")
    }

    #[test]
    fn new_tabs_open_below_the_active_one() {
        let (mut t, ids) = with(3);
        assert_eq!(show(&t), "0 1 2");
        t.activate(ids[0]);
        let n = t.insert(Node::Leaf(9), 9, None);
        assert_eq!(show(&t), "0 9 1 2");
        assert_eq!(t.active_id(), Some(ids[0]), "inserting doesn't switch");
        assert_ne!(n, ids[0]);
    }

    #[test]
    fn closing_goes_to_the_neighbor() {
        let (mut t, ids) = with(4);
        t.activate(ids[1]);
        t.remove(ids[1]);
        assert_eq!(t.active_id(), Some(ids[2]), "the one below");
        t.activate(ids[3]);
        t.remove(ids[3]);
        assert_eq!(t.active_id(), Some(ids[2]), "or above at the end");
        t.remove(ids[0]);
        assert_eq!(t.active_id(), Some(ids[2]), "closing another tab changes nothing");
        assert!(t.remove(ids[2]).is_some());
        assert_eq!((t.active_id(), t.is_empty()), (None, true));
        assert!(t.remove(ids[2]).is_none());
    }

    #[test]
    fn closing_prefers_the_same_group() {
        let (mut t, ids) = with(3);
        let g = t.new_group(ids[0], "a").unwrap();
        t.place(ids[1], Place::EndOf(Some(g)));
        assert_eq!(show(&t), "2 a[0 1]");
        let g2 = t.new_group(ids[2], "b").unwrap();
        t.move_group(g2, None);
        assert_eq!(show(&t), "a[0 1] b[2]");
        t.activate(ids[1]);
        t.remove(ids[1]);
        assert_eq!(t.active_id(), Some(ids[0]));
    }

    #[test]
    fn stepping_wraps_and_last_used_toggles() {
        let (mut t, ids) = with(3);
        assert_eq!(t.step(1), Some(ids[0]));
        assert_eq!(t.step(-1), Some(ids[1]));
        t.activate(ids[0]);
        assert_eq!(t.step(-1), Some(ids[2]));
        assert_eq!(t.previous(), Some(ids[2]));
        t.activate(ids[2]);
        assert_eq!(t.previous(), Some(ids[0]));
        assert_eq!(Tabs::<u32>::default().step(1), None);
    }

    #[test]
    fn dragging_joins_and_leaves_groups() {
        let (mut t, ids) = with(4);
        let g = t.new_group(ids[3], "g").unwrap();
        assert_eq!(show(&t), "0 1 2 g[3]");
        t.place(ids[0], Place::Before(ids[3]));
        assert_eq!(show(&t), "1 2 g[0 3]");
        t.place(ids[1], Place::EndOf(Some(g)));
        assert_eq!(show(&t), "2 g[0 3 1]");
        t.place(ids[3], Place::After(ids[2]));
        assert_eq!(show(&t), "2 3 g[0 1]");
        // No-ops and stale targets.
        let before = show(&t);
        t.place(ids[2], Place::Before(ids[2]));
        t.place(ids[2], Place::Before(999));
        t.place(ids[2], Place::EndOf(Some(999)));
        assert_eq!(show(&t), before);
        // The last tab leaving takes the group with it.
        t.place(ids[0], Place::EndOf(None));
        t.place(ids[1], Place::EndOf(None));
        assert_eq!(show(&t), "2 3 0 1");
        assert!(t.groups().is_empty());
    }

    #[test]
    fn nudging_walks_through_groups() {
        let (mut t, ids) = with(3);
        t.new_group(ids[2], "g");
        assert_eq!(show(&t), "0 1 g[2]");
        t.nudge(ids[0], true);
        assert_eq!(show(&t), "1 0 g[2]");
        t.nudge(ids[0], true);
        assert_eq!(show(&t), "1 g[0 2]");
        t.nudge(ids[0], true);
        assert_eq!(show(&t), "1 g[2 0]");
        t.nudge(ids[0], true);
        assert_eq!(show(&t), "1 g[2 0]", "nowhere further down");
        t.nudge(ids[2], false);
        assert_eq!(show(&t), "1 2 g[0]");
        t.nudge(ids[1], false);
        assert_eq!(show(&t), "1 2 g[0]", "nowhere further up");
        t.nudge(ids[1], true);
        t.nudge(ids[1], true);
        t.nudge(ids[2], true);
        assert_eq!(show(&t), "g[2 1 0]");
        t.nudge(ids[2], false);
        assert_eq!(show(&t), "2 g[1 0]", "out of the first group");
    }

    #[test]
    fn groups_reorder_and_dissolve() {
        let (mut t, ids) = with(3);
        let a = t.new_group(ids[0], "a").unwrap();
        let b = t.new_group(ids[1], "b").unwrap();
        assert_eq!(show(&t), "2 a[0] b[1]");
        t.move_group(b, Some(a));
        assert_eq!(show(&t), "2 b[1] a[0]");
        t.move_group(b, None);
        assert_eq!(show(&t), "2 a[0] b[1]");
        t.ungroup(a);
        assert_eq!(show(&t), "2 0 b[1]");
        assert!(t.group(a).is_none());
    }

    #[test]
    fn restoring_groups() {
        let g = |name: &str| Group { id: 0, name: name.into(), color: None, collapsed: true };
        let mut t = Tabs::default();
        let ids = t.restore_groups(vec![g("a"), g("empty"), g("b")]);
        for (pane, group) in [(0, None), (1, Some(ids[2])), (2, Some(ids[0]))] {
            let id = t.insert(Node::Leaf(pane), pane, Some(group));
            t.activate(id);
        }
        t.prune_all();
        assert_eq!(show(&t), "0 a[2] b[1]");
    }

    #[test]
    fn new_tabs_join_the_active_group() {
        let (mut t, ids) = with(2);
        t.new_group(ids[1], "g");
        t.activate(ids[1]);
        t.insert(Node::Leaf(5), 5, None);
        assert_eq!(show(&t), "0 g[1 5]");
        t.insert(Node::Leaf(6), 6, Some(None));
        assert_eq!(show(&t), "0 6 g[1 5]");
    }
}
