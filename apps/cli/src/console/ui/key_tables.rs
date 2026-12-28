//! What every key does, per view: the short hints and the full help.

// both lists are here next to each other, so when you add a key you see both and dont forget one.

use crate::console::types::View;

/// A key, and what it does.
pub(super) type KeyHelp = (&'static str, &'static str);

/// The keys every view has, as hinted on the bottom line.
pub(super) const SHARED_HINTS: &[KeyHelp] = &[("?", "help"), ("q", "quit")];

/// The keys every view has, as the help explains them.
pub(super) const SHARED_HELP: &[KeyHelp] = &[
    ("1 to 9", "switch view, numbered as in the bar above"),
    ("?", "this help"),
    ("q, ctrl-c", "quit"),
];

/// The keys worth a hint on the bottom line of a view.
pub(super) fn hints(view: View) -> &'static [KeyHelp] {
    match view {
        View::Units => &[
            ("j/k", "move"),
            ("⏎", "start/stop"),
            ("r", "restart"),
            ("l/h", "logs/units"),
            ("/", "search"),
            (":", "command"),
            ("o", "open url"),
        ],
        View::Collections => &[("j/k", "move"), ("c", "compact"), ("R", "refresh")],
        View::Config => &[("j/k", "scroll"), ("g", "top"), ("R", "re-read")],
        View::Device => &[("h", "htop"), ("n", "nvtop"), ("R", "refresh")],
    }
}

/// Every key of a view.
pub(super) fn help(view: View) -> &'static [KeyHelp] {
    match view {
        View::Units => &[
            ("j / k", "move selection, or scroll the log pane"),
            ("gg / G", "top, bottom. G on logs resumes following"),
            ("ctrl-d / ctrl-u", "half page in logs"),
            ("enter / s", "start or stop the selected unit"),
            ("x / r", "stop, restart the selected unit"),
            ("h / l, tab", "focus units, logs"),
            ("/ then n / N", "search the logs of the selected unit"),
            ("C", "clear the logs of the selected unit"),
            ("o", "open the URL of the unit in a browser"),
            (":start x  :stop x", "act on a unit by name"),
            (":<recipe> [args]", "run any just recipe"),
        ],
        View::Collections => &[
            ("j / k", "move between collections"),
            ("gg / G", "first, last collection"),
            ("c", "compact the selected collection, after y or n"),
            ("R", "refresh now instead of waiting for the interval"),
        ],
        View::Config => &[
            ("j / k", "scroll"),
            ("g", "top"),
            ("R", "read the configuration again"),
        ],
        View::Device => &[
            ("h", "hand the terminal to htop on this machine"),
            ("n", "hand the terminal to nvtop on this machine"),
            ("R", "refresh now instead of waiting for the interval"),
        ],
    }
}
