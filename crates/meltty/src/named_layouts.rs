//! Named layouts (`[layouts.NAME]`, see [`meltty_config::layouts`]): the
//! windows one opens, and a window's tabs and splits as one.

use std::ffi::OsString;
use std::path::Path;

use meltty_config::layouts::{
    Layout, LayoutNode, LayoutPane, LayoutWindow, PANE_COLOR_NAMES, PaneColor, SplitDirection,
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
    if config.invalid_layouts.iter().any(|n| n == name) {
        return format!("layout \"{name}\" is left out: its table in the config file has an error");
    }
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

/// The names of the layouts in the config file, valid or not, in
/// order: what Save Layout As… replaces only on a second Enter.
pub fn names_in_file(config: &meltty_config::Config) -> Vec<String> {
    let mut names: Vec<String> = config.layouts.keys().cloned().collect();
    names.extend(config.invalid_layouts.iter().cloned());
    names.sort();
    names.dedup();
    names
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

/// The layout node of a tab's split tree: chains of splits along one
/// axis become one split of several parts.
pub fn node_from_tree<P>(tree: SplitTree<P>, pane: &mut dyn FnMut(P) -> LayoutPane) -> LayoutNode {
    match tree {
        SplitTree::Pane(p) => LayoutNode::Pane(pane(p)),
        SplitTree::Split { axis, .. } => {
            let mut parts = Vec::new();
            flatten(tree, axis, 1.0, pane, &mut parts);
            let direction = match axis {
                Axis::Horizontal => SplitDirection::Right,
                Axis::Vertical => SplitDirection::Down,
            };
            LayoutNode::Split { direction, parts }
        }
    }
}

/// The parts of `tree` along `axis`, each with its share of `share`.
fn flatten<P>(
    tree: SplitTree<P>,
    axis: Axis,
    share: f64,
    pane: &mut dyn FnMut(P) -> LayoutPane,
    out: &mut Vec<(f64, LayoutNode)>,
) {
    match tree {
        SplitTree::Split {
            axis: a,
            ratio,
            first,
            second,
        } if a == axis => {
            let ratio = if ratio.is_finite() {
                ratio.clamp(0.0, 1.0)
            } else {
                0.5
            };
            flatten(*first, axis, share * ratio, pane, out);
            flatten(*second, axis, share * (1.0 - ratio), pane, out);
        }
        other => out.push((share, node_from_tree(other, pane))),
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

/// A pane's colour for a layout: the name of the theme's colour it is
/// (`pane_color` gave it), else its value.
pub fn pane_color(rgb: Rgb, colors: &Colors) -> PaneColor {
    PANE_COLOR_NAMES
        .iter()
        .find(|name| pane_rgb(PaneColor::Named(name), colors) == Some(rgb))
        .map_or(PaneColor::Rgb(rgb), |name| PaneColor::Named(name))
}

/// Shells: a pane running one is saved as a shell, not as a command.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "tcsh", "csh", "nu", "xonsh", "elvish",
    "pwsh", "login",
];

/// Whether `program` (a path or a name, a login shell's leading `-`
/// included) is a shell.
pub fn is_shell(program: &str) -> bool {
    let name = Path::new(program.trim_start_matches('-'))
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    SHELLS.contains(&name)
}

/// The command a saved layout runs in a pane: the job in its foreground
/// (`foreground`, its arguments as the process shows them), else the
/// program the pane was started with (`launched`), unless that is a
/// shell. A program that shows its whole command line as one argument
/// (as npm does) runs it through `sh -c`.
pub fn saved_command(
    launched: Option<&[OsString]>,
    foreground: Option<Vec<String>>,
) -> Option<Vec<String>> {
    let command = match foreground {
        Some(args) => args,
        None => launched?
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect(),
    };
    // A program that shows no name of its own cannot be started again.
    let program = command.first().filter(|p| !p.trim().is_empty())?;
    // A shell running a command line (`sh -c "npm run dev"`) is kept.
    if is_shell(program) && !command.iter().any(|a| a == "-c") {
        return None;
    }
    if let [line] = command.as_slice()
        && line.trim().contains(' ')
        && !Path::new(line).exists()
    {
        return Some(vec!["sh".into(), "-c".into(), line.trim().to_owned()]);
    }
    Some(command)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use meltty_config::layouts::LayoutTab;

    #[test]
    fn a_layout_left_out_for_an_error_is_not_called_unknown() {
        let mut config = meltty_config::Config::default();
        config.invalid_layouts.push("broken".to_owned());
        assert!(unknown("broken", &config).contains("has an error"));
        assert!(unknown("typo", &config).contains("no layout named"));
    }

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
        // And back: the chain is one split of three again.
        let mut n = 0;
        let back = node_from_tree(tree, &mut |_| {
            n += 1;
            pane(["a", "b", "c", "d"][n - 1])
        });
        let LayoutNode::Split { parts, .. } = &back else {
            panic!()
        };
        assert_eq!(parts.len(), 3);
        assert!((parts[1].0 - 0.25).abs() < 1e-9);
        assert_eq!(back.panes().len(), 4);
    }

    #[test]
    fn layouts_not_valid_are_in_the_file_too() {
        let src = concat!(
            "[layouts.dev]\ntabs = [{}]\n",
            "[layouts.bad]\ntabs = [{ split = \"sideways\", panes = [{}, {}] }]\n",
            "[layouts.alpha]\ntabs = 3\n",
        );
        let loaded = meltty_config::parse(src).unwrap();
        assert_eq!(names_in_file(&loaded.config), ["alpha", "bad", "dev"]);
    }

    #[test]
    fn colours_by_theme_name() {
        let colors = Colors::default();
        for name in PANE_COLOR_NAMES {
            let rgb = pane_rgb(PaneColor::Named(name), &colors).unwrap();
            assert_eq!(pane_color(rgb, &colors), PaneColor::Named(name), "{name}");
        }
        let own = Rgb::new(1, 2, 3);
        assert_eq!(pane_color(own, &colors), PaneColor::Rgb(own));
    }

    #[test]
    fn saved_commands_leave_shells_out() {
        let args = |a: &[&str]| Some(a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(saved_command(None, None), None);
        assert_eq!(saved_command(None, args(&["-zsh"])), None);
        assert_eq!(saved_command(None, args(&["", "x"])), None);
        assert_eq!(saved_command(None, args(&["/bin/bash", "-l"])), None);
        assert_eq!(
            saved_command(None, args(&["htop", "-d", "5"])),
            args(&["htop", "-d", "5"])
        );
        assert_eq!(
            saved_command(None, args(&["npm run dev"])),
            args(&["sh", "-c", "npm run dev"])
        );
        let launched = [
            OsString::from("tail"),
            OsString::from("-f"),
            OsString::from("log"),
        ];
        assert_eq!(
            saved_command(Some(&launched), None),
            args(&["tail", "-f", "log"])
        );
        assert_eq!(saved_command(Some(&[OsString::from("fish")]), None), None);
        let line = ["sh", "-c", "npm run dev"].map(OsString::from);
        assert_eq!(
            saved_command(Some(&line), None),
            args(&["sh", "-c", "npm run dev"])
        );
    }
}
