//! Decides which page target the panel follows as agents open and close tabs.

use super::cdp::TargetInfo;

const PAGE_KIND: &str = "page";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FollowChange {
    Unchanged,
    Switch(String),
    NeedBlank,
}

#[derive(Debug, Default)]
pub struct TargetFollower {
    current: Option<String>,
    /// Known pages, least recently seen first.
    pages: Vec<String>,
}

impl TargetFollower {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// A newly created page takes over. Returns the target to switch to, if it changed.
    pub fn on_created(&mut self, info: &TargetInfo) -> Option<String> {
        if info.kind != PAGE_KIND {
            return None;
        }
        self.touch(&info.target_id);
        self.follow(&info.target_id)
    }

    /// An info change with `attached` set on a page other than the current one means something
    /// else (an agent's `select_page`) activated it. Changes on the followed page, including the
    /// attach caused by following it, keep the current target.
    pub fn on_changed(&mut self, info: &TargetInfo) -> Option<String> {
        if info.kind != PAGE_KIND {
            return None;
        }
        if !self.pages.contains(&info.target_id) {
            self.pages.insert(0, info.target_id.clone());
        }
        // An agent's browser tool may attach to every open page when it connects, so attaching
        // alone never moves the panel off its page; only a first page or a new page does.
        if self.current.is_some() {
            return None;
        }
        self.touch(&info.target_id);
        self.follow(&info.target_id)
    }

    pub fn on_destroyed(&mut self, target_id: &str) -> FollowChange {
        self.pages.retain(|page| page != target_id);
        if self.current.as_deref() != Some(target_id) {
            return FollowChange::Unchanged;
        }
        match self.pages.last().cloned() {
            Some(next) => {
                self.current = Some(next.clone());
                FollowChange::Switch(next)
            }
            None => {
                self.current = None;
                FollowChange::NeedBlank
            }
        }
    }

    fn touch(&mut self, target_id: &str) {
        self.pages.retain(|page| page != target_id);
        self.pages.push(target_id.to_owned());
    }

    fn follow(&mut self, target_id: &str) -> Option<String> {
        if self.current.as_deref() == Some(target_id) {
            return None;
        }
        self.current = Some(target_id.to_owned());
        Some(target_id.to_owned())
    }
}

#[cfg(test)]
#[path = "targets_tests.rs"]
mod tests;
