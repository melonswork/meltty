//! Named layouts (`[layouts.NAME]`, see [`meltty_config::layouts`]): the
//! windows one opens.

use std::ffi::OsString;

use meltty_config::layouts::{
    Layout, LayoutNode, LayoutPane, LayoutWindow, PaneColor, SplitDirection,
};
use meltty_config::{Colors, Rgb};
use meltty_mux::{Axis, SplitTree, Tab};

use crate::config;
use crate::layout::Mux;
use crate::pane::{PaneId, PaneLaunch};
use crate::pane_title::color_choices;
use crate::session::WindowSetup;

/// What to say when there is no layout `name` in `config`.
pub fn unknown(name: &str, config: &meltty_config::Config) -> String {
    let known: Vec<&str> = config.layouts.keys().map(String::as_str).collect();
    if known.is_empty() {
        format!("no layout named \"{name}\": the config file has no [layouts]")
    } else {
        format!(
            "no layout named \"{name}\" (there are: {})",
            known.join(", ")
        )
    }
}

/// The windows `layout` opens, with fresh pane ids; colours by name are
/// the theme's (`colors`). Directories that do not exist are left out
/// (the pane starts where new windows start).
pub fn window_setups(layout: &Layout, colors: &Colors) -> Vec<WindowSetup> {
    layout
        .windows
        .iter()
        .filter_map(|window| window_setup(window, colors))
        .collect()
}

fn window_setup(window: &LayoutWindow, colors: &Colors) -> Option<WindowSetup> {
    let mut mux: Option<Mux> = None;
    let mut launches = Vec::new();
    let mut names = Vec::new();
    let mut pane_names = Vec::new();
    let mut pane_colors = Vec::new();
    for tab in &window.tabs {
        let tree = to_tree(&tab.root, &mut |pane| {
            let id = PaneId::next();
            let cwd = pane.cwd.clone().filter(|dir| {
                let exists = dir.is_dir();
                if !exists {
                    log::warn!("layout: {} is not a directory", dir.display());
                }
                exists
            });
            let command = pane
                .command
                .as_ref()
                .map(|c| c.iter().map(OsString::from).collect());
            launches.push((id, PaneLaunch { command, cwd }));
            if let Some(name) = &pane.name {
                pane_names.push((id, name.clone()));
            }
            if let Some(rgb) = pane.color.and_then(|c| pane_rgb(c, colors)) {
                pane_colors.push((id, config::term_rgb(rgb)));
            }
            id
        });
        let panes: Vec<PaneId> = tree.panes().into_iter().copied().collect();
        let focused = panes.get(tab.focused).or(panes.first()).copied()?;
        // Invariant: fresh ids are unique.
        let Ok(tab_model) = Tab::from_split_tree(tree, focused) else {
            continue;
        };
        if let Some(name) = &tab.name {
            names.push((tab_model.id(), name.clone()));
        }
        match &mut mux {
            None => mux = Some(Mux::new(tab_model)),
            Some(mux) => {
                let _ = mux.add_tab(tab_model);
            }
        }
    }
    let mut mux = mux?;
    let _ = mux.select(window.active.min(mux.len() - 1));
    Some(WindowSetup {
        mux,
        launches,
        names,
        pane_names,
        pane_colors,
        frame: None,
    })
}

/// The mux's split tree for `node`: a split of more than two parts is a
/// chain of two-part splits, each giving its first part its share of
/// what is left.
fn to_tree(node: &LayoutNode, pane: &mut dyn FnMut(&LayoutPane) -> PaneId) -> SplitTree<PaneId> {
    match node {
        LayoutNode::Pane(p) => SplitTree::Pane(pane(p)),
        LayoutNode::Split { direction, parts } => chain(axis(*direction), parts, pane),
    }
}

fn chain(
    axis: Axis,
    parts: &[(f64, LayoutNode)],
    pane: &mut dyn FnMut(&LayoutPane) -> PaneId,
) -> SplitTree<PaneId> {
    match parts {
        [] => SplitTree::Pane(pane(&LayoutPane::default())),
        [(_, only)] => to_tree(only, pane),
        [(share, first), rest @ ..] => {
            let total: f64 = share + rest.iter().map(|(s, _)| s).sum::<f64>();
            let ratio = if total > 0.0 { share / total } else { 0.5 };
            let first = to_tree(first, pane);
            SplitTree::split(axis, ratio, first, chain(axis, rest, pane))
        }
    }
}

fn axis(direction: SplitDirection) -> Axis {
    match direction {
        SplitDirection::Right => Axis::Horizontal,
        SplitDirection::Down => Axis::Vertical,
    }
}

/// The colour a layout's pane colour stands for with the theme's
/// `colors`.
pub fn pane_rgb(color: PaneColor, colors: &Colors) -> Option<Rgb> {
    match color {
        PaneColor::Rgb(rgb) => Some(rgb),
        PaneColor::Named(name) => color_choices(colors)
            .into_iter()
            .find(|(title, _)| title.eq_ignore_ascii_case(name))
            .and_then(|(_, rgb)| rgb),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use meltty_config::layouts::LayoutTab;

    fn pane(name: &str) -> LayoutPane {
        LayoutPane {
            name: Some(name.to_owned()),
            ..LayoutPane::default()
        }
    }

    fn split(direction: SplitDirection, parts: Vec<(f64, LayoutNode)>) -> LayoutNode {
        LayoutNode::Split { direction, parts }
    }

    fn names(tree: &SplitTree<PaneId>, setup: &WindowSetup) -> Vec<String> {
        tree.panes()
            .iter()
            .map(|id| {
                let found = setup.pane_names.iter().find(|(p, _)| p == *id);
                found.map_or_else(String::new, |(_, n)| n.clone())
            })
            .collect()
    }

    #[test]
    fn a_split_of_three_is_a_chain_of_two() {
        let root = split(
            SplitDirection::Right,
            vec![
                (0.5, LayoutNode::Pane(pane("a"))),
                (
                    0.25,
                    split(
                        SplitDirection::Down,
                        vec![
                            (0.5, LayoutNode::Pane(pane("b"))),
                            (0.5, LayoutNode::Pane(pane("c"))),
                        ],
                    ),
                ),
                (0.25, LayoutNode::Pane(pane("d"))),
            ],
        );
        let window = LayoutWindow {
            tabs: vec![
                LayoutTab {
                    name: Some("code".into()),
                    root: root.clone(),
                    focused: 2,
                },
                LayoutTab {
                    name: None,
                    root: LayoutNode::Pane(LayoutPane {
                        command: Some(vec!["htop".into()]),
                        cwd: Some(PathBuf::from("/nonexistent/dir")),
                        color: Some(PaneColor::Named("green")),
                        ..LayoutPane::default()
                    }),
                    focused: 0,
                },
            ],
            active: 1,
        };
        let colors = Colors::default();
        let setups = window_setups(
            &Layout {
                windows: vec![window],
            },
            &colors,
        );
        let [setup] = setups.as_slice() else {
            panic!("{setups:?}")
        };
        assert_eq!(setup.mux.len(), 2);
        assert_eq!(setup.mux.active(), 1);
        let first = &setup.mux.tabs()[0];
        let tree = first.split_tree();
        assert_eq!(names(&tree, setup), ["a", "b", "c", "d"]);
        let SplitTree::Split {
            axis,
            ratio,
            second,
            ..
        } = &tree
        else {
            panic!("{tree:?}")
        };
        assert_eq!((*axis, *ratio), (Axis::Horizontal, 0.5));
        let SplitTree::Split { axis, ratio, .. } = second.as_ref() else {
            panic!()
        };
        assert_eq!((*axis, *ratio), (Axis::Horizontal, 0.5));
        assert_eq!(first.focused(), *tree.panes()[2]);
        assert_eq!(setup.names, [(first.id(), "code".to_owned())]);
        // The other tab's pane runs its command; a missing directory is
        // left out.
        let (_, launch) = &setup.launches[4];
        assert_eq!(launch.command, Some(vec![OsString::from("htop")]));
        assert_eq!(launch.cwd, None);
        let green = pane_rgb(PaneColor::Named("green"), &colors);
        let green = config::term_rgb(green.unwrap());
        assert_eq!(setup.pane_colors, [(setup.launches[4].0, green)]);
    }
}
