//! What is remembered between runs: windows, tabs, groups, splits, directories. Never
//! what was on the screen or typed, except, with `resume_programs`, the command line of a
//! program [`crate::resume`] knows how to start again.

use crate::panes::{Axis, Node};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// More than anyone keeps open; bounds what a damaged file can make us start.
const MAX_PANES: usize = 128;
const MAX_RECENT: usize = 100;
/// Beyond this, being visited more doesn't say anything.
const MAX_VISITS: u32 = 1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub windows: Vec<WindowState>,
    /// Directories visited, best first.
    pub recent: Vec<Recent>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recent {
    pub path: String,
    pub visits: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// x, y, width, height.
    pub bounds: Option<[f32; 4]>,
    pub maximized: bool,
    pub active: usize,
    pub groups: Vec<GroupState>,
    pub tabs: Vec<TabState>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupState {
    pub name: String,
    pub color: Option<u8>,
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: Option<u8>,
    /// Index into `groups`.
    #[serde(default)]
    pub group: Option<usize>,
    /// Index of the focused pane, in reading order.
    #[serde(default)]
    pub focused: usize,
    pub layout: Layout,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneState {
    pub cwd: Option<String>,
    /// Shell profile id; `None` is the default shell.
    pub profile: Option<String>,
    /// Typed at the first prompt to bring back what was running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Pane(PaneState),
    /// Side by side.
    Row(f32, Box<Layout>, Box<Layout>),
    /// Stacked.
    Column(f32, Box<Layout>, Box<Layout>),
}

impl Layout {
    pub fn from_node(n: &Node<PaneState>) -> Self {
        match n {
            Node::Leaf(p) => Layout::Pane(p.clone()),
            Node::Split { axis, ratio, a, b } => {
                let (a, b) = (Box::new(Self::from_node(a)), Box::new(Self::from_node(b)));
                if *axis == Axis::Row { Layout::Row(*ratio, a, b) } else { Layout::Column(*ratio, a, b) }
            }
        }
    }

    pub fn into_node(self) -> Node<PaneState> {
        let (axis, ratio, a, b) = match self {
            Layout::Pane(p) => return Node::Leaf(p),
            Layout::Row(r, a, b) => (Axis::Row, r, a, b),
            Layout::Column(r, a, b) => (Axis::Column, r, a, b),
        };
        let ratio = if ratio.is_finite() { ratio.clamp(0.1, 0.9) } else { 0.5 };
        Node::Split { axis, ratio, a: Box::new(a.into_node()), b: Box::new(b.into_node()) }
    }

    fn panes(&self) -> usize {
        match self {
            Layout::Pane(_) => 1,
            Layout::Row(_, a, b) | Layout::Column(_, a, b) => a.panes() + b.panes(),
        }
    }
}

impl WindowState {
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }
}

impl Session {
    fn sanitize(mut self) -> Self {
        let mut budget = MAX_PANES;
        for w in &mut self.windows {
            w.tabs.retain(|t| {
                let n = t.layout.panes();
                let fits = n <= budget;
                budget -= if fits { n } else { 0 };
                fits
            });
            w.bounds = w.bounds.filter(|b| b.iter().all(|v| v.is_finite()) && b[2] >= 100.0 && b[3] >= 100.0);
        }
        self.windows.retain(|w| !w.is_empty());
        self.recent.truncate(MAX_RECENT);
        self
    }

    /// Count a visit to `path` and keep the list ordered by how useful it is.
    pub fn visit(&mut self, path: &str) {
        let mut entry = match self.recent.iter().position(|r| r.path == path) {
            Some(i) => self.recent.remove(i),
            None => Recent { path: path.to_string(), visits: 0 },
        };
        entry.visits = (entry.visits + 1).min(MAX_VISITS);
        // Frequent directories stay near the top, but the newest is always within reach.
        let at = self.recent.iter().position(|r| r.visits <= entry.visits * 2).unwrap_or(self.recent.len());
        self.recent.insert(at.min(9), entry);
        self.recent.truncate(MAX_RECENT);
    }
}

fn path() -> Option<PathBuf> {
    // As administrator, accela is a program apart with tabs of its own.
    let name = if accela_sys::ipc::is_elevated() { "session-admin.json" } else { "session.json" };
    Some(accela_sys::paths::state_dir()?.join(name))
}

/// The saved session, or an empty one if there is none or it can't be read.
pub fn load() -> Session {
    let text = path().and_then(|p| std::fs::read_to_string(p).ok());
    text.and_then(|t| serde_json::from_str::<Session>(&t).ok()).unwrap_or_default().sanitize()
}

pub fn save(s: &Session) {
    let Some(path) = path() else { return };
    let result = serde_json::to_vec_pretty(s)
        .map_err(std::io::Error::other)
        .and_then(|json| accela_sys::paths::write_atomic(&path, &json));
    if let Err(e) = result {
        eprintln!("accela: cannot save the session: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(cwd: &str) -> Layout {
        Layout::Pane(PaneState { cwd: Some(cwd.into()), profile: None, resume: None })
    }

    fn tab(layout: Layout) -> TabState {
        TabState { name: None, color: None, group: None, focused: 0, layout }
    }

    fn parse(s: &str) -> Session {
        serde_json::from_str::<Session>(s).unwrap_or_default().sanitize()
    }

    #[test]
    fn round_trip() {
        let layout = Layout::Row(
            0.3,
            Box::new(pane("/a")),
            Box::new(Layout::Column(0.5, Box::new(pane("/b")), Box::new(pane("/c")))),
        );
        let s = Session {
            windows: vec![WindowState {
                bounds: Some([1.0, 2.0, 800.0, 600.0]),
                groups: vec![GroupState { name: "work".into(), color: Some(2), collapsed: true }],
                tabs: vec![TabState { name: Some("api".into()), group: Some(0), focused: 2, ..tab(layout.clone()) }],
                ..Default::default()
            }],
            recent: vec![Recent { path: "/a".into(), visits: 3 }],
        };
        assert_eq!(parse(&serde_json::to_string(&s).unwrap()), s);
        assert_eq!(Layout::from_node(&layout.clone().into_node()), layout);
    }

    #[test]
    fn damaged_files_are_harmless() {
        assert_eq!(parse("not json"), Session::default());
        assert_eq!(parse("{}"), Session::default());
        assert_eq!(parse(r#"{"windows":[{"tabs":[]}]}"#), Session::default(), "empty windows are dropped");
        let s = parse(
            r#"{"future":1,"windows":[{"bounds":[0,0,1,1],"tabs":[{"layout":{"row":[9.0,{"pane":{}},{"pane":{"x":1}}]}}]}]}"#,
        );
        assert_eq!(s.windows[0].bounds, None);
        assert!(matches!(s.windows[0].tabs[0].layout.clone().into_node(), Node::Split { ratio: 0.9, .. }));
        // Nested far deeper than any real layout: rejected by the parser, not a stack overflow.
        let deep = format!("{}{}", r#"{"windows":[{"tabs":[{"layout":"#, r#"{"row":[0.5,{"pane":{}},"#.repeat(100_000));
        assert_eq!(parse(&deep), Session::default());
    }

    #[test]
    fn the_number_of_panes_is_bounded() {
        let w = WindowState { tabs: (0..500).map(|_| tab(pane("/"))).collect(), ..Default::default() };
        assert_eq!(Session { windows: vec![w], recent: vec![] }.sanitize().windows[0].tabs.len(), MAX_PANES);
    }

    #[test]
    fn recent_directories_rank_by_use() {
        let mut s = Session::default();
        for _ in 0..5 {
            s.visit("/work");
        }
        for i in 0..30 {
            s.visit(&format!("/once{i}"));
        }
        let order: Vec<&str> = s.recent.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(order[0], "/work");
        assert_eq!(order[1], "/once29", "the newest comes right after");
        for i in 0..500 {
            s.visit(&format!("/x{i}"));
        }
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0].path, "/work");
    }
}
