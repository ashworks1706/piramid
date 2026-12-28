//! The commands typed after a colon.

use crate::console::types::Command;

/// Parses the text typed on the command line.
pub fn parse_command(text: &str) -> Command {
    let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    let Some((name, arguments)) = words.split_first() else {
        return Command::Unknown("empty command".to_owned());
    };
    let unit = arguments.join(" ");
    match name.as_str() {
        "q" => Command::Quit,
        "start" | "stop" | "restart" if unit.is_empty() => {
            Command::Unknown(format!("{name} needs a unit name"))
        }
        "start" => Command::Start(unit),
        "stop" => Command::Stop(unit),
        "restart" => Command::Restart(unit),
        "help" => Command::Help,
        "clear" => Command::Clear,
        // not one of our words? then its probably a just recipe.
        _ => Command::Just(words),
    }
}
